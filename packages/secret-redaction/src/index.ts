// The single secret redaction engine for TypeScript (lane P3-V). All rules live in rules.json;
// this file only interprets them. crates/goat2-secret-redaction (src/lib.rs) interprets the same
// file, and both must pass fixtures.json (see test/fixtures.test.ts and the Rust tests).
// Dialect (rules.json $comment): ASCII-only patterns, RegExp without the u flag, so flag i folds
// ASCII case only and classes match UTF-16 units, as the Rust engine's byte regexes do.
import rules from "../rules.json" with { type: "json" };
import { labelNamesSecret, SENSITIVE_FIELD_LABEL_PATTERN } from "./sensitiveLabels.ts";
import {
  canMatchExposedBoundary,
  redactSnapshot,
  type CompiledRule,
  type RedactSpan,
  type SnapshotHelpers,
  type TextRule,
} from "./spans.ts";

/** The attributes of a form field that decide whether its value is a secret. */
export interface FieldAttributes {
  readonly type?: string | null;
  readonly autocomplete?: string | null;
  readonly name?: string | null;
  readonly id?: string | null;
  readonly ariaLabel?: string | null;
  readonly placeholder?: string | null;
  readonly title?: string | null;
  readonly label?: string | null;
  /** What the field holds, when the caller knows it. Only "" matters: see SECRET_ENTRY_WARNING_PATTERN. */
  readonly value?: string | null;
}

export function isSensitiveFieldLabel(text: string | null | undefined): boolean {
  return typeof text === "string" && text.length > 0 && SENSITIVE_FIELD_LABEL_PATTERN.test(text);
}

const REPLACEMENT: string = rules.replacement;
const fieldTypes = new Set(rules.fields.types.map(asciiLower));
const excludedFieldTypes = new Set((rules.fields.excludedTypes ?? []).map(asciiLower));
const fieldAutocomplete = new Set(rules.fields.autocomplete.map(asciiLower));
const secretName = new RegExp(rules.secretName.pattern, rules.secretName.flags);
const exemptNumericTokenName = new RegExp(rules.exemptNumericTokenName.pattern, rules.exemptNumericTokenName.flags);

const compileRules = (list: TextRule[]): CompiledRule[] =>
  list.map((rule) => ({
    rule,
    regex: new RegExp(rule.pattern, `g${rule.flags}`),
    anchoredRegex: canMatchExposedBoundary(rule) ? new RegExp(rule.pattern, `y${rule.flags}`) : null,
    issuer: rule.kind === "luhn" ? new RegExp(rule.issuerPrefix) : null,
    notFollowedBy: rule.kind !== "named" && rule.notFollowedBy ? new RegExp(`(?:${rule.notFollowedBy})`, "y") : null,
    followedBy: rule.kind === "regex" && rule.followedBy ? new RegExp(`(?:${rule.followedBy})`, "y") : null,
  }));

const textRules = compileRules(rules.text as TextRule[]);
const profiles = (rules as { profiles?: Record<string, TextRule[]> }).profiles ?? {};
const diagnosticRules = compileRules(profiles.diagnostic ?? []);

/** ASCII-only lower case, as the Rust engine (and the i flag without u) folds. */
function asciiLower(value: string): string {
  return value.replace(/[A-Z]/g, (c) => String.fromCharCode(c.charCodeAt(0) + 32));
}

/** Whether a field holds a secret: its value must never be captured, logged or mirrored. */
export function isSensitiveField(field: FieldAttributes): boolean {
  if (field.type) {
    const lowerType = asciiLower(field.type);
    if (excludedFieldTypes.has(lowerType)) return false;
    if (fieldTypes.has(lowerType)) return true;
  }
  const tokens = asciiLower(field.autocomplete ?? "").split(/[\t\n\f\r ]+/);
  if (tokens.some((token) => fieldAutocomplete.has(token))) return true;
  if (rules.fields.nameOrIdMatchesSecretName) {
    for (const value of [field.name, field.id]) if (value && secretName.test(value)) return true;
  }
  for (const hint of [field.name, field.id, field.ariaLabel, field.placeholder, field.title, field.label]) {
    if (hint && labelNamesSecret(hint, field.value === "")) return true;
  }
  return false;
}

/** %XX escapes decoded only where they encode ASCII; anything else stays as written. */
function decodePercentAscii(value: string): string {
  return value.replace(/%([0-7][0-9A-Fa-f])/g, (_, hex: string) => String.fromCharCode(parseInt(hex, 16)));
}

const JSON_SIMPLE_ESCAPES: Record<string, string> = {
  '"': '"',
  "\\": "\\",
  "/": "/",
  b: "\b",
  f: "\f",
  n: "\n",
  r: "\r",
  t: "\t",
};

/** JSON string escapes decoded; \\uXXXX only below 0x80, any other code unit becomes U+FFFD (no pattern
 *  matches it, so both engines agree). Anything that is not a valid escape stays as written. */
function decodeJsonAscii(value: string): string {
  return value.replace(/\\(?:u([0-9A-Fa-f]{4})|(["\\/bfnrt]))/g, (whole, hex: string | undefined, simple: string | undefined) => {
    if (hex !== undefined) {
      const code = parseInt(hex, 16);
      return code < 0x80 ? String.fromCharCode(code) : "\uFFFD";
    }
    return simple !== undefined ? (JSON_SIMPLE_ESCAPES[simple] ?? whole) : whole;
  });
}

function decodeName(raw: string, how: "percent-ascii" | "json-ascii" | undefined): string {
  if (how === "percent-ascii") return decodePercentAscii(raw);
  if (how === "json-ascii") return decodeJsonAscii(raw);
  return raw;
}

function luhn(digits: string): boolean {
  let sum = 0;
  for (let i = 0; i < digits.length; i++) {
    let d = digits.charCodeAt(digits.length - 1 - i) - 48;
    if (i % 2 === 1) {
      d *= 2;
      if (d > 9) d -= 9;
    }
    sum += d;
  }
  return sum % 10 === 0;
}

// Exact bounded lowercase UUID, goat[-/] plus eight hex digits, or lowercase-letter
// prefix plus underscore and 32 hex digits are exempt. An adversary can disguise a
// card as one of these IDs; this rule protects against accidental exposure only.
function insideGeneratedId(text: string, start: number, end: number): boolean {
  const bounded = (a: number, b: number) =>
    !/[A-Za-z0-9_-]/.test(text.charAt(a - 1)) && !/[A-Za-z0-9_-]/.test(text.charAt(b));
  for (let at = Math.max(0, end - 36); at <= start; at++) {
    for (const len of [36, 13]) {
      if (
        at + len >= end &&
        at + len <= text.length &&
        bounded(at, at + len) &&
        /^(?:[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}|goat[-/][0-9a-f]{8})$/.test(
          text.slice(at, at + len),
        )
      ) {
        return true;
      }
    }
  }
  for (let underscore = Math.max(0, end - 33); underscore <= start; underscore++) {
    const suffix = text.slice(underscore, underscore + 33);
    if (underscore + 33 < end || !/^_[0-9a-f]{32}$/.test(suffix)) continue;
    let at = underscore;
    while (/[a-z]/.test(text.charAt(at - 1))) at--;
    if (at < underscore && bounded(at, underscore + 33)) return true;
  }
  return false;
}

// A hash digest in hex (SHA-1, -256, -384 or -512) can hold a digit run that passes the card check by chance. The
// whole run of letters and digits around the candidate must be one: exactly that long, hex in one letter case, with
// an a, b, c or e in it. Card systems pad card numbers and Track 2 data with F and use D as a separator, so a run
// with no other letter is still taken for a card. An edge of the slice counts as the end of the run only where the
// text itself ends, and a run right after a replacement marker is never exempt: part of it may be gone.
function insideHexDigest(slice: string, start: number, end: number, atTextStart: boolean, atTextEnd: boolean): boolean {
  const alnum = /[A-Za-z0-9]/;
  let from = start;
  while (from > 0 && end - from <= 128 && alnum.test(slice.charAt(from - 1))) from--;
  let to = end;
  while (to < slice.length && to - from <= 128 && alnum.test(slice.charAt(to))) to++;
  if ((from === 0 && !atTextStart) || (to === slice.length && !atTextEnd) || slice.charAt(from - 1) === "]") return false;
  const run = slice.slice(from, to);
  return (
    [40, 64, 96, 128].includes(run.length) &&
    (/^(?=.*[abce])[0-9a-f]+$/.test(run) || /^(?=.*[ABCE])[0-9A-F]+$/.test(run))
  );
}

function collectCardsInSlice(
  slice: string,
  baseOffset: number,
  { rule, regex, issuer, notFollowedBy }: CompiledRule,
  priority: number,
  textLength: number,
  out: RedactSpan[],
): void {
  if (rule.kind !== "luhn") return;
  const prefixed = rule.id === "card-number-alphanumeric-prefix";
  let search = 0;
  while (search < slice.length) {
    // The prefix grammar's ^ is relative to each resumed search.
    const input = prefixed ? slice.slice(search) : slice;
    regex.lastIndex = prefixed ? 0 : search;
    const match = regex.exec(input);
    if (!match) break;
    const candidate = match[rule.digitsGroup];
    if (candidate === undefined) throw new Error("Card rule did not capture its digits group");
    const start = (prefixed ? search : 0) + match.index + match[0].length - candidate.length;
    const end = start + candidate.length;
    const digits = candidate.replace(/[^0-9]/g, "");
    if (notFollowedBy) notFollowedBy.lastIndex = end;
    if (
      !(notFollowedBy?.test(slice) ?? false) &&
      !insideGeneratedId(slice, start, end) &&
      digits.length >= rule.minDigits &&
      digits.length <= rule.maxDigits &&
      (issuer?.test(digits) ?? true) &&
      luhn(digits) &&
      !insideHexDigest(slice, start, end, baseOffset === 0, baseOffset + slice.length === textLength)
    ) {
      out.push({ start: baseOffset + start, end: baseOffset + end, priority });
    }
    if (prefixed) {
      search = end;
      while (
        /[0-9]/.test(slice.charAt(search)) ||
        (slice[search] === "-" && /[0-9]/.test(slice.charAt(search + 1)))
      ) {
        search++;
      }
    } else {
      // A bounded match can overlap another valid or exempt candidate.
      search = start + 1;
    }
  }
}

function collectExposedCardAtStart(
  gap: string,
  baseOffset: number,
  { rule, anchoredRegex, issuer, notFollowedBy }: CompiledRule,
  priority: number,
  out: RedactSpan[],
): void {
  if (rule.kind !== "luhn" || !anchoredRegex) return;
  anchoredRegex.lastIndex = 0;
  const match = anchoredRegex.exec(gap);
  if (!match) return;
  const candidate = match[rule.digitsGroup];
  if (candidate === undefined) return;
  const start = match.index + match[0].length - candidate.length;
  const end = start + candidate.length;
  const digits = candidate.replace(/[^0-9]/g, "");
  if (notFollowedBy) notFollowedBy.lastIndex = end;
  if (
    !(notFollowedBy?.test(gap) ?? false) &&
    !insideGeneratedId(gap, start, end) &&
    digits.length >= rule.minDigits &&
    digits.length <= rule.maxDigits &&
    (issuer?.test(digits) ?? true) &&
    luhn(digits)
  ) {
    out.push({ start: baseOffset + start, end: baseOffset + end, priority });
  }
}

const snapshotHelpers: SnapshotHelpers = {
  replacement: REPLACEMENT,
  secretName,
  exemptNumericTokenName,
  decodeName,
  collectCardsInSlice,
  collectExposedCardAtStart,
};

/** Replaces every secret the ruleset recognises in `text` with the replacement marker. */
export function redactText(text: string): string {
  return redactSnapshot(text, [], textRules, snapshotHelpers);
}

/** The diagnostic profile, then redactText's rules, for diagnostic text (failed-turn and exit reasons, RPC
 *  errors, probe messages): credential-named fields in free text, bare hex runs of 32+ characters
 *  and short sk- keys. Not for logs or snapshots (it removes git SHAs). */
export function redactDiagnosticText(text: string): string {
  // The profile first: its matches are wider (an sk- key with a "." part), so a base rule never
  // cuts a credential short and leaves its tail behind (review r1).
  return redactSnapshot(text, diagnosticRules, textRules, snapshotHelpers);
}

export const REDACTION_REPLACEMENT = REPLACEMENT;

export { checkBlockedEvaluateExpression, type EvaluateGuardVerdict } from "./evaluateGuard.ts";
export * from "./pageWitness.ts";
export { SENSITIVE_CARD_PART_PATTERN, SENSITIVE_FIELD_LABEL_PATTERN, SENSITIVE_NAME_PART_PATTERN } from "./sensitiveLabels.ts";
export { SENSITIVE_FIELD_PAGE_SOURCE } from "./pageFieldCheck.ts";
export { networkRanges, sensitiveSurfaces } from "./surfaces.ts";
