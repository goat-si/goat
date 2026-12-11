// Cookie redaction & cross-call coverage eligibility for DeliverySession and AutomationWitnessActions.
// Excludes short (<12 chars), low-entropy, locale/currency/boolean/city/domain/timestamp, and non-HttpOnly
// UI preference/consent/analytics cookies from both text masking and coverage tracking, while keeping
// user-entered filledSecrets, @goat2/secret-redaction credential patterns, JWTs, high-entropy tokens,
// CSRF/auth/session cookies, and server-owned HttpOnly tokens strictly fail-closed.
import type { Cookie } from "./pageSecrets.ts";

/** Values (and forms) of 3 characters or more are tracked for Tier 1 sensitive fields and filledSecrets. */
export const COVERAGE_MIN_VALUE = 3;
/** Minimum ambient cookie value length eligible for masking/coverage (excludes locale/currency/short codes). */
export const COVERAGE_MIN_COOKIE_VALUE = 12;

const MIN_COOKIE_UNIQUE_CHARS = 6;
const MIN_COOKIE_ENTROPY_BITS = 2.5;
const MIN_NON_HTTPONLY_COOKIE_ENTROPY_BITS = 3.0;
const LOW_ENTROPY_COVERAGE_TOKENS: ReadonlySet<string> = new Set(["on", "off", "true", "false", "yes", "no"]);

const UI_PREFERENCE_COOKIE_NAME =
  /^(?:theme|mdn[-_]?theme|color[-_]?(?:scheme|mode)|dark[-_]?mode|lang(?:uage)?|locale|preferred[-_]?locale|region[-_]?locale|i18n[-_]?prefs?|lc-[a-z0-9_-]+|currency(?:[-_]?code)?|alt[-_]?currency|timezone|tz|region|country(?:[-_]?code)?|geo(?:[-_][a-z0-9]+)?|city|metro|skin|layout|view|sort|consent|cookie[-_]?consent|optanon[-_]?(?:consent|alert[-_]?box[-_]?closed)|onetrust[-_a-z0-9]*|gdpr(?:[-_a-z0-9]*)?|ccpa(?:[-_a-z0-9]*)?|euconsent(?:[-_a-z0-9]*)?|sp-cdn|csm-hit|ab[-_]?test|pref|prefs|ui[-_]?prefs?|font[-_]?size|sidebar|banner|dismissed|utm[-_][a-z0-9_-]+|traffic[-_]?src|referrer|market|site[-_]?(?:host|domain)|feature[-_]?flag|item[-_]?count|store[-_]?id|_ga(?:_[a-z0-9]+)?|_gid|_gat(?:_[a-z0-9]+)?|_fbp|_fbc|_gcl_[a-z]+|_uet(?:vid|sid)|_clck|_clsk|_hj[a-z0-9_-]*|_ttp|_pin_unauth|amcv(?:s)?_[a-z0-9@._-]+|s_(?:cc|sq|vi)|mbox|ajs_anonymous_id)$/i;

export const SECRET_COOKIE_NAME =
  /token|secret|passw|credential|authoriz|^auth$|api[-_]?key|csrf|xsrf|jwt|oauth|otp|cvc|cvv|^sid$|(?:^|[._-])sid$|(?:^|[._-])(?:[a-z0-9]*sess(?:ion)?(?:[-_.]?(?:id|key|token|secret|auth|hash|sig|cookie|\d+))?)$/i;

const JWT_TOKEN_PATTERN = /^eyJ[A-Za-z0-9_-]{8,}\.eyJ[A-Za-z0-9_-]{4,}\.[A-Za-z0-9_-]{8,}$/;
const IANA_TIMEZONE_PATTERN = /^[A-Za-z_]+\/[A-Za-z_]+(?:\/[A-Za-z_]+)?$/;
const LOCALE_LIST_PATTERN =
  /^[a-z]{2,3}(?:[-_][A-Za-z]{2,4})?(?:[,;]\s*[a-z]{2,3}(?:[-_][A-Za-z]{2,4})?(?:;q=[01](?:\.\d+)?)?)*$/i;
const BARE_DOMAIN_OR_ORIGIN_PATTERN =
  /^(?:https?:\/\/)?(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,24}(?::\d{1,5})?\/?$/i;
const PLAIN_LOWERCASE_SLUG_PATTERN = /^[a-z][a-z\s._:/,;=-]*$/;
const PLAIN_TITLE_PHRASE_PATTERN = /^[A-Z][a-z]+(?:[\s_+-]+[A-Za-z][a-z]*)*$/;
const ANALYTICS_CLIENT_ID_PATTERN = /^(?:GA\d+\.\d+\.\d+\.\d+|fb\.\d+\.\d+\.\d+|v\d+\.\d+\.\d+)$/i;
const DATE_OR_VERSION_PATTERN = /^(?:\d{4}-\d{2}-\d{2}(?:[T ]\d{2}:\d{2}(?::\d{2})?(?:Z|[+-]\d{2}:?\d{2})?)?|\d+(?:\.\d+){1,3})$/;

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

function hasTokenCharacterDiversity(value: string): boolean {
  // Long hex tokens (>= 24 hex chars) have single-case letters + digits or pure hex.
  if (/^[0-9a-f]{24,}$/i.test(value)) return true;
  let classes = 0;
  if (/[a-z]/.test(value)) classes += 1;
  if (/[A-Z]/.test(value)) classes += 1;
  if (/[0-9]/.test(value)) classes += 1;
  if (/[^A-Za-z0-9\s]/.test(value)) classes += 1;
  return classes >= 2;
}

function isLowEntropyPreferenceValue(value: string): boolean {
  const trimmed = value.trim();
  if (LOW_ENTROPY_COVERAGE_TOKENS.has(trimmed.toLowerCase())) return true;
  if (new Set(value).size < MIN_COOKIE_UNIQUE_CHARS) return true;
  if (shannonEntropy(value) < MIN_COOKIE_ENTROPY_BITS) return true;
  if (IANA_TIMEZONE_PATTERN.test(trimmed)) return true;
  if (LOCALE_LIST_PATTERN.test(trimmed)) return true;
  if (BARE_DOMAIN_OR_ORIGIN_PATTERN.test(trimmed)) return true;
  if (PLAIN_LOWERCASE_SLUG_PATTERN.test(trimmed)) return true;
  if (PLAIN_TITLE_PHRASE_PATTERN.test(trimmed)) return true;
  if (ANALYTICS_CLIENT_ID_PATTERN.test(trimmed)) return true;
  if (DATE_OR_VERSION_PATTERN.test(trimmed)) return true;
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
 * Decides whether a cookie belongs in DeliverySession masking and witness checks.
 * Always keeps user-entered filledSecrets, recognized credential patterns/JWTs, server-owned HttpOnly tokens
 * (>= 12 chars), and high-entropy/credential-named tokens, while excluding short (<12 chars) and low-entropy
 * locale/currency/boolean/city/domain/analytics/consent cookies that otherwise shred public webpage text.
 */
export function shouldRedactCookie(
  cookie: Cookie,
  redactTextFn?: (text: string) => string,
): boolean {
  const value = cookie.value;
  if (value === "") return false;
  if (cookie.filled === true) return true;
  if (JWT_TOKEN_PATTERN.test(value.trim())) return true;
  if (redactTextFn && redactTextFn(value) !== value) return true;
  if (value.length < COVERAGE_MIN_COOKIE_VALUE) return false;
  const trimmed = value.trim();
  if (LOW_ENTROPY_COVERAGE_TOKENS.has(trimmed.toLowerCase())) return false;
  const secretNamed = SECRET_COOKIE_NAME.test(cookie.name);
  // HttpOnly cookies (>= 12 chars) are server-owned session/auth state and stay strictly fail-closed,
  // excluding only obvious non-secret metadata (domains, timezones, locales, UI preference names) when not secret-named.
  if (cookie.httpOnly === true) {
    if (secretNamed) return true;
    if (UI_PREFERENCE_COOKIE_NAME.test(cookie.name)) return false;
    if (BARE_DOMAIN_OR_ORIGIN_PATTERN.test(trimmed) || IANA_TIMEZONE_PATTERN.test(trimmed) || LOCALE_LIST_PATTERN.test(trimmed)) {
      return false;
    }
    return true;
  }
  const uniqueChars = new Set(value).size;
  const entropy = shannonEntropy(value);
  if (uniqueChars < MIN_COOKIE_UNIQUE_CHARS || entropy < MIN_COOKIE_ENTROPY_BITS) return false;
  if (!secretNamed && UI_PREFERENCE_COOKIE_NAME.test(cookie.name)) return false;
  if (!secretNamed && isLowEntropyPreferenceValue(value)) return false;
  if (!secretNamed && (entropy < MIN_NON_HTTPONLY_COOKIE_ENTROPY_BITS || !hasTokenCharacterDiversity(value))) {
    return false;
  }
  return true;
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
