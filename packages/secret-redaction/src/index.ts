// The single secret redaction engine for TypeScript (lane P3-V). All rules live in rules.json;
// this file only interprets them. crates/goat2-secret-redaction (src/lib.rs) interprets the same
// file, and both must pass fixtures.json (see test/fixtures.test.ts and the Rust tests).
// Dialect (rules.json $comment): ASCII-only patterns, RegExp without the u flag, so flag i folds
// ASCII case only and classes match UTF-16 units, as the Rust engine's byte regexes do.
import rules from "../rules.json" with { type: "json" };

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
}

/**
 * Unicode sensitive field label/attribute matcher (BD-203): covers Korean/CJK and ASCII
 * credential/PII hints on name/id/aria-label/placeholder/title/AX name while staying outside
 * rules.json so rules.json remains ASCII-byte-identical with Rust.
 */
export const SENSITIVE_FIELD_LABEL_PATTERN =
  /(?:비밀\s*번호|인증\s*번호|주민\s*(?:등록\s*)?번호|카드\s*번호|계좌\s*번호|보안\s*카드|보안\s*문자|보안\s*코드|간편\s*비밀\s*번호|결제\s*비밀\s*번호|유효\s*기간|생년\s*월일|암호|패스워드|密码|验证码|身份证|银行卡|パスワード|暗証番号|パスコード|\b(?:pass(?:word|wd|phrase)?|cvv|cvc|otp|totp|2fa|mfa|ssn|pin[-_ ]?code|verification[-_ ]?code|api[-_ ]?key|credit[-_ ]?card|card[-_ ]?num)\b)/i;

export function isSensitiveFieldLabel(text: string | null | undefined): boolean {
  return typeof text === "string" && text.length > 0 && SENSITIVE_FIELD_LABEL_PATTERN.test(text);
}

type TextRule =
  | { id: string; kind: "regex"; pattern: string; flags: string; keep: number[]; separator: string; wrap?: string; notFollowedBy?: string }
  | { id: string; kind: "named"; pattern: string; flags: string; nameGroup: number; keep: number[]; wrap: string; decodeName?: "percent-ascii" | "json-ascii" }
  | {
      id: string;
      kind: "luhn";
      pattern: string;
      flags: string;
      keep: number[];
      digitsGroup: number;
      minDigits: number;
      maxDigits: number;
      issuerPrefix: string;
      notFollowedBy?: string;
    };

const REPLACEMENT: string = rules.replacement;
const fieldTypes = new Set(rules.fields.types.map(asciiLower));
const excludedFieldTypes = new Set((rules.fields.excludedTypes ?? []).map(asciiLower));
const fieldAutocomplete = new Set(rules.fields.autocomplete.map(asciiLower));
const secretName = new RegExp(rules.secretName.pattern, rules.secretName.flags);
type CompiledRule = { rule: TextRule; regex: RegExp; issuer: RegExp | null; notFollowedBy: RegExp | null };
const compileRules = (list: TextRule[]): CompiledRule[] =>
  list.map((rule) => ({
    rule,
    regex: new RegExp(rule.pattern, `g${rule.flags}`),
    issuer: rule.kind === "luhn" ? new RegExp(rule.issuerPrefix) : null,
    notFollowedBy: rule.kind !== "named" && rule.notFollowedBy ? new RegExp(`(?:${rule.notFollowedBy})`, "y") : null,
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
    if (hint && SENSITIVE_FIELD_LABEL_PATTERN.test(hint)) return true;
  }
  return false;
}

/** Whether a name (a field, header, JSON key or query parameter) names a credential. */
export function isSecretName(name: string): boolean {
  return secretName.test(name);
}

/** %XX escapes decoded only where they encode ASCII; anything else stays as written. */
function decodePercentAscii(value: string): string {
  return value.replace(/%([0-7][0-9A-Fa-f])/g, (_, hex: string) => String.fromCharCode(parseInt(hex, 16)));
}

const JSON_SIMPLE_ESCAPES: Record<string, string> = { '"': '"', "\\": "\\", "/": "/", b: "\b", f: "\f", n: "\n", r: "\r", t: "\t" };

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
      if (at + len >= end && at + len <= text.length && bounded(at, at + len) &&
          /^(?:[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}|goat[-/][0-9a-f]{8})$/.test(text.slice(at, at + len))) return true;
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

type MarkerFormat = { prefix: string; suffix: string };
type CardSpan = { start: number; end: number; format?: MarkerFormat };
type CredentialEdit = { start: number; end: number; outputStart: number; outputEnd: number; format: MarkerFormat };

function mergeCardSpan(spans: CardSpan[], span: CardSpan): void {
  const last = spans[spans.length - 1];
  if (last && span.start < last.end) {
    last.end = Math.max(last.end, span.end);
    if (!last.format && span.format) last.format = span.format;
  } else {
    spans.push(span);
  }
}

// Each edit replaces a single interval. Map card ranges through those edits, folding
// partial intersections into the credential's marker and dropping fully covered cards.
function projectCards(cards: CardSpan[], edits: CredentialEdit[]): CardSpan[] {
  const projected: CardSpan[] = [];
  let i = 0;
  for (const card of cards) {
    let first = edits[i];
    while (first && first.end <= card.start) first = edits[++i];
    const previous = edits[i - 1];
    const shift = (previous?.outputEnd ?? 0) - (previous?.end ?? 0);
    if (!first || first.start >= card.end) {
      mergeCardSpan(projected, { ...card, start: card.start + shift, end: card.end + shift });
      continue;
    }
    if (first.start <= card.start && first.end >= card.end) continue;

    let last = first;
    for (let next = edits[i + 1]; next && next.start < card.end; next = edits[i + 1]) {
      last = next;
      i++;
    }
    mergeCardSpan(projected, {
      start: first.start <= card.start ? first.outputStart : card.start + shift,
      end: last.outputEnd + Math.max(0, card.end - last.end),
      format: first.start <= card.start ? first.format : (card.format ?? first.format),
    });
  }
  return projected;
}

function applyCredentialRule(
  text: string,
  cards: CardSpan[],
  { rule, regex, notFollowedBy }: CompiledRule,
): { text: string; cards: CardSpan[] } {
  if (rule.kind === "luhn") return { text, cards };

  const edits: CredentialEdit[] = [];
  const wrap = rule.wrap ?? "";
  const format = { prefix: (rule.kind === "regex" ? rule.separator : "") + wrap, suffix: wrap };
  const parts: string[] = [];
  let outputLength = 0;
  let emitted = 0;
  for (const match of text.matchAll(regex)) {
    const end = match.index + match[0].length;
    if (notFollowedBy) {
      notFollowedBy.lastIndex = end;
      if (notFollowedBy.test(text)) continue;
    }
    if (rule.kind === "named" && !secretName.test(decodeName(match[rule.nameGroup] ?? "", rule.decodeName))) {
      continue;
    }
    // The keep captures cover the contiguous prefix of the match.
    const start = rule.keep.reduce((offset, group) => offset + (match[group]?.length ?? 0), match.index);
    if (rule.id === "query-secret-param") {
      const value = text.slice(start, end);
      if (value === REPLACEMENT || value.toUpperCase() === "%5BREDACTED%5D") continue;
    }
    const before = text.slice(emitted, start);
    parts.push(before);
    outputLength += before.length;
    const outputStart = outputLength;
    const replacement = format.prefix + REPLACEMENT + format.suffix;
    parts.push(replacement);
    outputLength += replacement.length;
    if (cards.length) {
      edits.push({ start, end, outputStart, outputEnd: outputLength, format });
    }
    emitted = end;
  }
  return {
    text: parts.length ? parts.join("") + text.slice(emitted) : text,
    cards: edits.length ? projectCards(cards, edits) : cards,
  };
}

// Find both card grammars on the original input. Card validation and generated-ID boundaries
// depend on bytes that a credential rule (or another card) may already cover.
function findCards(text: string, cardRules: CompiledRule[]): CardSpan[] {
  let cards: CardSpan[] = [];
  for (const { rule, regex, issuer, notFollowedBy } of cardRules) {
    if (rule.kind !== "luhn") continue;
    const spans: CardSpan[] = [];
    const prefixed = rule.id === "card-number-alphanumeric-prefix";
    let search = 0;
    while (search < text.length) {
      // The prefix grammar's ^ is relative to each resumed search.
      const input = prefixed ? text.slice(search) : text;
      regex.lastIndex = prefixed ? 0 : search;
      const match = regex.exec(input);
      if (!match) break;
      const candidate = match[rule.digitsGroup];
      if (candidate === undefined) throw new Error("Card rule did not capture its digits group");
      const start = (prefixed ? search : 0) + match.index + match[0].length - candidate.length;
      const end = start + candidate.length;
      const digits = candidate.replace(/[^0-9]/g, "");
      if (notFollowedBy) notFollowedBy.lastIndex = end;
      if (!(notFollowedBy?.test(text) ?? false) && !insideGeneratedId(text, start, end) &&
          digits.length >= rule.minDigits && digits.length <= rule.maxDigits &&
          (issuer?.test(digits) ?? true) && luhn(digits)) spans.push({ start, end });
      if (prefixed) {
        search = end;
        while (/[0-9]/.test(text.charAt(search)) ||
          (text[search] === "-" && /[0-9]/.test(text.charAt(search + 1)))) search++;
      } else {
        // A bounded match can overlap another valid or exempt candidate.
        search = start + 1;
      }
    }
    cards = mergeCardLists(cards, spans);
  }
  return cards;
}

// Each scanner emits spans in order, so a merge is linear.
function mergeCardLists(left: CardSpan[], right: CardSpan[]): CardSpan[] {
  const spans: CardSpan[] = [];
  let i = 0;
  let next = left[i];
  for (const span of right) {
    while (next && next.start <= span.start) {
      mergeCardSpan(spans, next);
      next = left[++i];
    }
    mergeCardSpan(spans, span);
  }
  for (; next; next = left[++i]) mergeCardSpan(spans, next);
  return spans;
}

const cardRules = textRules.filter(({ rule }) => rule.kind === "luhn");
const credentialRules = textRules.filter(({ rule }) => rule.kind !== "luhn");

function redactWith(text: string, first: CompiledRule[]): string {
  let state = { text, cards: findCards(text, cardRules) };
  for (const compiled of first) state = applyCredentialRule(state.text, state.cards, compiled);
  for (const compiled of credentialRules) state = applyCredentialRule(state.text, state.cards, compiled);
  if (state.text !== text) {
    // A credential replacement can expose a new card boundary, e.g. after an AWS key.
    state.cards = mergeCardLists(state.cards, findCards(state.text, cardRules));
  }
  const parts: string[] = [];
  let emitted = 0;
  for (const { start, end, format } of state.cards) {
    parts.push(state.text.slice(emitted, start), format?.prefix ?? "", REPLACEMENT, format?.suffix ?? "");
    emitted = end;
  }
  parts.push(state.text.slice(emitted));
  return parts.join("");
}

/** Replaces every secret the ruleset recognises in `text` with the replacement marker. */
export function redactText(text: string): string {
  return redactWith(text, []);
}

/** The diagnostic profile, then redactText's rules, for diagnostic text (failed-turn and exit reasons, RPC
 *  errors, probe messages): credential-named fields in free text, bare hex runs of 32+ characters
 *  and short sk- keys. Not for logs or snapshots (it removes git SHAs). */
export function redactDiagnosticText(text: string): string {
  // The profile first: its matches are wider (an sk- key with a "." part), so a base rule never
  // cuts a credential short and leaves its tail behind (review r1).
  return redactWith(text, diagnosticRules);
}

export const REDACTION_REPLACEMENT = REPLACEMENT;

export { checkBlockedEvaluateExpression, type EvaluateGuardVerdict } from "./evaluateGuard.ts";
export * from "./pageWitness.ts";
