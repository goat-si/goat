// Cookie redaction & cross-call coverage eligibility for DeliverySession and AutomationWitnessActions.
// Strict two-factor default-allow (fail-closed) policy:
// - NEVER exclude any cookie by cookie name alone, and NEVER exclude any cookie by value shape alone.
// - User-entered filledSecrets (`filled: true`), JWTs, @goat2/secret-redaction matches, and
//   SECRET_COOKIE_NAME cookies (>= 3 chars) are ALWAYS protected.
// - Any other cookie (>= 3 chars) is protected by default unless BOTH:
//   (1) its cookie name matches the explicit UI/preference/analytics allowlist (`UI_PREFERENCE_COOKIE_NAME`), AND
//   (2) its value matches the explicit public non-credential metadata grammar (`isFinitePublicMetadataValue` for
//       HttpOnly cookies, or `isPublicPreferenceValue` for non-HttpOnly cookies).
import type { Cookie } from "./pageSecrets.ts";

/** Values (and forms) of 3 characters or more are tracked for Tier 1 sensitive fields and filledSecrets. */
export const COVERAGE_MIN_VALUE = 3;
/** Reference length for long-form cookie tokens (matches prior DeliverySession constant). */
export const COVERAGE_MIN_COOKIE_VALUE = 12;

const HIGH_ENTROPY_SINGLE_CLASS_BITS = 3.5;
const LOW_ENTROPY_COVERAGE_TOKENS: ReadonlySet<string> = new Set(["on", "off", "true", "false", "yes", "no"]);
const ISO_CURRENCY_CODES: ReadonlySet<string> = new Set([
  "USD", "EUR", "GBP", "JPY", "KRW", "CNY", "CAD", "AUD", "CHF", "HKD", "SGD", "NZD",
  "SAR", "TRY", "AED", "INR", "BRL", "MXN", "SEK", "NOK", "DKK", "PLN", "CZK", "HUF",
  "ILS", "ZAR", "THB", "VND", "IDR", "MYR", "PHP", "TWD", "QAR", "KWD", "BHD", "OMR",
]);
const KNOWN_IANA_TIMEZONES: ReadonlySet<string> = (() => {
  const zones = new Set<string>(["UTC", "GMT", "Etc/UTC", "Etc/GMT"]);
  try {
    for (const tz of Intl.supportedValuesOf("timeZone")) zones.add(tz);
  } catch {
    // Fallback minimal set if runtime lacks Intl.supportedValuesOf.
  }
  return zones;
})();
const COMMON_PUBLIC_TLDS: ReadonlySet<string> = new Set([
  "com", "org", "net", "edu", "gov", "io", "co", "app", "dev", "ai",
  "info", "biz", "shop", "store", "travel", "cloud", "site", "online",
  "example", "test", "local", "invalid",
]);

const UI_PREFERENCE_COOKIE_NAME =
  /^(?:theme|mdn[-_]?theme|color[-_]?scheme|(?:[a-z0-9_-]*[-_])?mode|lang(?:uage)?|(?:[a-z0-9_-]*[-_])?locale|preferredlocale|i18n[-_]?prefs?|lc-[a-z0-9_-]+|(?:[a-z0-9_-]*[-_])?currency(?:[-_]?code)?|timezone|tz|region|country(?:[-_]?code)?|geo(?:[-_][a-z0-9]+)?|city|metro|skin|layout|view|sort|consent|cookie[-_]?consent|optanon[-_]?(?:consent|alert[-_]?box[-_]?closed)|onetrust[-_a-z0-9]*|gdpr(?:[-_a-z0-9]*)?|ccpa(?:[-_a-z0-9]*)?|euconsent(?:[-_a-z0-9]*)?|sp-cdn|csm-hit|ab[-_]?test|pref|prefs|ui[-_]?prefs?|font[-_]?size|sidebar|banner|dismissed|utm[-_][a-z0-9_-]+|traffic[-_]?src|referrer|market|site[-_]?(?:host|domain)|feature[-_]?flag|item[-_]?count|store[-_]?id|_ga(?:_[a-z0-9]+)?|_gid|_gat(?:_[a-z0-9]+)?|_fbp|_fbc|_gcl_[a-z]+|_uet(?:vid|sid)|_clck|_clsk|_hj[a-z0-9_-]*|_ttp|_pin_unauth|amcv(?:s)?_[a-z0-9@._-]+|s_(?:cc|sq|vi)|mbox|ajs_anonymous_id)$/i;

export const SECRET_COOKIE_NAME =
  /token|secret|passw|credential|authoriz|^auth$|api[-_]?key|csrf|xsrf|jwt|oauth|otp|cvc|cvv|^sid$|(?:^|[._-])sid$|(?:^|[._-])(?:[a-z0-9]*sess(?:ion)?(?:[-_.]?(?:id|key|token|secret|auth|hash|sig|cookie|\d+))?)$/i;

const JWT_TOKEN_PATTERN = /^eyJ[A-Za-z0-9_-]{8,}\.eyJ[A-Za-z0-9_-]{4,}\.[A-Za-z0-9_-]{8,}$/;
const STRICT_SINGLE_LOCALE_PATTERN = /^[a-z]{2}(?:[-_](?:[A-Z]{2}|[a-z]{2}|[A-Z][a-z]{3}(?:[-_][A-Z]{2})?))$/;
const LOCALE_LIST_PATTERN =
  /^[a-z]{2,3}(?:[-_][A-Za-z]{2,4})?(?:[,;]\s*[a-z]{2,3}(?:[-_][A-Za-z]{2,4})?(?:;q=[01](?:\.\d+)?)?)*$/i;
const ORIGIN_WITH_SCHEME_PATTERN =
  /^https?:\/\/(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,24}(?::\d{1,5})?\/?$/;
const LOWERCASE_HOSTNAME_PATTERN = /^(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+([a-z]{2,24})$/;
const DELIMITED_LOWERCASE_SLUG_PATTERN = /^[a-z]{2,12}(?:[-_\s][a-z]{2,12})+$/;
const PLAIN_TITLE_WORD_PATTERN = /^[A-Z][a-z]{2,}$/;
const PLAIN_TITLE_PHRASE_PATTERN = /^[A-Z][a-z]+(?:[\s_+-]+[A-Za-z][a-z]*)+$/;
const ANALYTICS_CLIENT_ID_PATTERN = /^(?:GA\d+\.\d+\.\d+\.\d+|fb\.\d+\.\d+\.\d+|v\d+\.\d+\.\d+)$/i;
const DATE_OR_VERSION_PATTERN =
  /^(?:\d{4}-\d{2}-\d{2}(?:[T ]\d{2}:\d{2}(?::\d{2})?(?:Z|[+-]\d{2}:?\d{2})?)?|\d+(?:\.\d+){1,3}|(?:Mon|Tue|Wed|Thu|Fri|Sat|Sun)[+\s]+(?:Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec)[+\s]+\d{1,2}[+\s]+\d{4}(?:[+\s\d:%A-Z-]+)?)$/i;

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

/** Hostname labels this long or longer (hyphens dropped) are checked for token-like randomness. */
const OPAQUE_HOST_LABEL_MIN_CHARS = 8;
const OPAQUE_HOST_MIXED_MIN_DIGITS = 3;
const OPAQUE_HOST_MIXED_MIN_BITS = 3;
const OPAQUE_HOST_LONG_LABEL_CHARS = 16;
const OPAQUE_HOST_LETTER_RUN_CHARS = 12;
const OPAQUE_HOST_LETTER_RUN_MAX_VOWEL_SHARE = 0.2;
const OPAQUE_HOST_LETTER_RUN_MIN_BITS = 3.2;
/** Labels this long whose characters are nearly all distinct read as random, vowels or not. */
const OPAQUE_HOST_DISTINCT_LABEL_MIN_BITS = 3.8;

/**
 * True when a hostname label reads like an opaque token: hex/base36 ids mixing several digits with
 * letters, long high-entropy runs, or long letter runs with almost no vowels. Real host labels
 * (`developer`, `s3-us-west-2`, `cdn77`, `internationalization`) stay below every bound.
 */
function isOpaqueHostLabel(label: string): boolean {
  const compact = label.replace(/-/g, "");
  if (compact.length < OPAQUE_HOST_LABEL_MIN_CHARS) return false;
  let digits = 0;
  let letters = 0;
  let vowels = 0;
  for (const ch of compact) {
    if (ch >= "0" && ch <= "9") digits += 1;
    else {
      letters += 1;
      if ("aeiouy".includes(ch)) vowels += 1;
    }
  }
  const bits = shannonEntropy(compact);
  if (digits >= OPAQUE_HOST_MIXED_MIN_DIGITS && letters >= 2 && bits >= OPAQUE_HOST_MIXED_MIN_BITS) return true;
  if (compact.length >= OPAQUE_HOST_LONG_LABEL_CHARS && digits > 0 && bits >= HIGH_ENTROPY_SINGLE_CLASS_BITS) {
    return true;
  }
  if (compact.length >= OPAQUE_HOST_LONG_LABEL_CHARS && bits >= OPAQUE_HOST_DISTINCT_LABEL_MIN_BITS) return true;
  return (
    letters >= OPAQUE_HOST_LETTER_RUN_CHARS &&
    vowels / letters < OPAQUE_HOST_LETTER_RUN_MAX_VOWEL_SHARE &&
    bits >= OPAQUE_HOST_LETTER_RUN_MIN_BITS
  );
}

/**
 * True when any label left of the TLD (a leading `www` aside) is opaque, or when short labels only
 * look harmless because a token was split across them (`a8f3.k2j9.x7q1.com`).
 */
function hasOpaqueHostLabels(host: string): boolean {
  const labels = host.split(".");
  const body = labels.slice(0, -1).filter((label, index) => !(index === 0 && label === "www"));
  if (body.some(isOpaqueHostLabel)) return true;
  return body.length > 1 && isOpaqueHostLabel(body.join(""));
}

function isBareHostnameOrOrigin(trimmed: string): boolean {
  if (ORIGIN_WITH_SCHEME_PATTERN.test(trimmed)) {
    let host: string;
    try {
      host = new URL(trimmed).hostname;
    } catch {
      return false;
    }
    return !hasOpaqueHostLabels(host);
  }
  const match = LOWERCASE_HOSTNAME_PATTERN.exec(trimmed);
  const tld = match?.[1];
  if (!tld) return false;
  if (hasOpaqueHostLabels(trimmed)) return false;
  if (COMMON_PUBLIC_TLDS.has(tld)) return true;
  const labels = trimmed.split(".");
  return tld.length === 2 && (labels[0] === "www" || labels.length >= 3);
}

const UI_SEGMENT_VALUE_KEYWORDS: ReadonlySet<string> = new Set([
  "light", "dark", "system", "auto", "default", "none", "compact", "grid", "list", "noskin", "direct",
]);

function isFinitePublicMetadataValue(trimmed: string): boolean {
  if (LOW_ENTROPY_COVERAGE_TOKENS.has(trimmed.toLowerCase())) return true;
  if (ISO_CURRENCY_CODES.has(trimmed)) return true;
  if (STRICT_SINGLE_LOCALE_PATTERN.test(trimmed)) return true;
  if (KNOWN_IANA_TIMEZONES.has(trimmed)) return true;
  if (/^\d{1,4}$/.test(trimmed)) return true;
  if (isBareHostnameOrOrigin(trimmed)) return true;
  return false;
}

function isPublicPreferenceSegment(key: string, trimmed: string): boolean {
  if (SECRET_COOKIE_NAME.test(key)) return false;
  if (trimmed === "" || /^\d{1,3}$/.test(trimmed)) return true;
  const lower = trimmed.toLowerCase();
  if (LOW_ENTROPY_COVERAGE_TOKENS.has(lower) || UI_SEGMENT_VALUE_KEYWORDS.has(lower)) return true;
  if (ISO_CURRENCY_CODES.has(trimmed)) return true;
  if (STRICT_SINGLE_LOCALE_PATTERN.test(trimmed)) return true;
  if (KNOWN_IANA_TIMEZONES.has(trimmed)) return true;
  if (isBareHostnameOrOrigin(trimmed)) return true;
  if (ANALYTICS_CLIENT_ID_PATTERN.test(trimmed)) return true;
  if (DATE_OR_VERSION_PATTERN.test(trimmed)) return true;
  if (PLAIN_TITLE_PHRASE_PATTERN.test(trimmed)) return true;
  if (DELIMITED_LOWERCASE_SLUG_PATTERN.test(trimmed) && shannonEntropy(trimmed) < HIGH_ENTROPY_SINGLE_CLASS_BITS) {
    return true;
  }
  return false;
}

function isPublicPreferenceValue(trimmed: string): boolean {
  const lower = trimmed.toLowerCase();
  if (LOW_ENTROPY_COVERAGE_TOKENS.has(lower) || UI_SEGMENT_VALUE_KEYWORDS.has(lower)) return true;
  if (ISO_CURRENCY_CODES.has(trimmed)) return true;
  if (LOCALE_LIST_PATTERN.test(trimmed)) return true;
  if (KNOWN_IANA_TIMEZONES.has(trimmed)) return true;
  if (isBareHostnameOrOrigin(trimmed)) return true;
  if (ANALYTICS_CLIENT_ID_PATTERN.test(trimmed)) return true;
  if (DATE_OR_VERSION_PATTERN.test(trimmed)) return true;
  if (/^\d{1,4}$/.test(trimmed)) return true;
  if (PLAIN_TITLE_WORD_PATTERN.test(trimmed) || PLAIN_TITLE_PHRASE_PATTERN.test(trimmed)) return true;
  if (DELIMITED_LOWERCASE_SLUG_PATTERN.test(trimmed) && shannonEntropy(trimmed) < HIGH_ENTROPY_SINGLE_CLASS_BITS) {
    return true;
  }
  if (trimmed.includes("=") && /[&;]/.test(trimmed)) {
    const parts = trimmed.split(/[&;]+/).filter(Boolean);
    if (
      parts.length >= 2 &&
      parts.every((part) => {
        const eq = part.indexOf("=");
        return eq > 0 && isPublicPreferenceSegment(part.slice(0, eq).trim(), part.slice(eq + 1).trim());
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
 * Decides whether a cookie belongs in DeliverySession masking and witness checks.
 * Strict two-factor default-allow (fail-closed) policy:
 * - Always keeps filledSecrets (`filled: true`), JWTs, and values matched by `@goat2/secret-redaction`.
 * - Secret-named cookies (`SECRET_COOKIE_NAME`) >= 3 chars are always kept regardless of value format/entropy.
 * - Any other cookie >= 3 chars is kept by default unless BOTH its cookie name is in
 *   `UI_PREFERENCE_COOKIE_NAME` AND its value matches the explicit public non-credential metadata grammar
 *   (`isFinitePublicMetadataValue` for HttpOnly cookies, `isPublicPreferenceValue` for non-HttpOnly cookies).
 */
export function shouldRedactCookie(
  cookie: Cookie,
  redactTextFn?: (text: string) => string,
): boolean {
  const value = cookie.value;
  if (value === "") return false;
  if (cookie.filled === true) return true;
  const trimmed = value.trim();
  if (JWT_TOKEN_PATTERN.test(trimmed)) return true;
  if (redactTextFn && redactTextFn(value) !== value) return true;

  if (SECRET_COOKIE_NAME.test(cookie.name)) {
    return trimmed.length >= COVERAGE_MIN_VALUE;
  }
  if (trimmed.length < COVERAGE_MIN_VALUE) return false;
  if (!UI_PREFERENCE_COOKIE_NAME.test(cookie.name)) return true;
  if (cookie.httpOnly === true) {
    return !isFinitePublicMetadataValue(trimmed);
  }
  return !isPublicPreferenceValue(trimmed);
}

/**
 * Decides whether a cookie belongs in thread-wide split-fragment coverage refusal.
 */
export function shouldTrackCookieCoverage(
  cookie: Cookie,
  redactTextFn?: (text: string) => string,
): boolean {
  if (cookie.filled === true) return shouldTrackValueCoverage(cookie.value);
  return shouldRedactCookie(cookie, redactTextFn);
}

/**
 * Expands eligible cookies for masking, coverage, and witness checks.
 * When a structured `k=v&k2=v2` cookie passes `shouldRedactCookie`, also extracts every
 * non-public segment value (>= 3 chars) so standalone appearances of an embedded credential
 * segment are masked, coverage-tracked, and witness-guarded alongside the composite cookie.
 */
export function expandRedactedCookies(
  cookies: ReadonlyArray<Cookie>,
  redactTextFn?: (text: string) => string,
): ReadonlyArray<{ readonly cookie: Cookie; readonly trackCoverage: boolean }> {
  const out: Array<{ readonly cookie: Cookie; readonly trackCoverage: boolean }> = [];
  for (const cookie of cookies) {
    if (!shouldRedactCookie(cookie, redactTextFn)) continue;
    const trackCoverage = shouldTrackCookieCoverage(cookie, redactTextFn);
    out.push({ cookie, trackCoverage });
    const trimmed = cookie.value.trim();
    if (!trimmed.includes("=") || !/[&;]/.test(trimmed)) continue;
    const parts = trimmed.split(/[&;]+/).filter(Boolean);
    if (parts.length < 2) continue;
    for (const part of parts) {
      const eq = part.indexOf("=");
      if (eq <= 0) continue;
      const segKey = part.slice(0, eq).trim();
      const segVal = part.slice(eq + 1).trim();
      if (segVal.length < COVERAGE_MIN_VALUE) continue;
      if (isPublicPreferenceSegment(segKey, segVal)) continue;
      out.push({
        cookie: {
          name: `${cookie.name}.${segKey}`,
          value: segVal,
          ...(cookie.filled === true ? { filled: true } : {}),
          ...(cookie.httpOnly === true ? { httpOnly: true } : {}),
        },
        trackCoverage: shouldTrackValueCoverage(segVal),
      });
    }
  }
  return out;
}
