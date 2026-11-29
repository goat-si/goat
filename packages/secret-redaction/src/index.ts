// The single secret redaction engine for TypeScript (lane P3-V). All rules live in rules.json;
// this file only interprets them. crates/goat2-host/src/secrets/redact.rs interprets the same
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
}

type TextRule =
  | { id: string; kind: "regex"; pattern: string; flags: string; keep: number[]; separator: string }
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
    };

const REPLACEMENT: string = rules.replacement;
const fieldTypes = new Set(rules.fields.types.map(asciiLower));
const fieldAutocomplete = new Set(rules.fields.autocomplete.map(asciiLower));
const secretName = new RegExp(rules.secretName.pattern, rules.secretName.flags);
const textRules = (rules.text as TextRule[]).map((rule) => ({
  rule,
  regex: new RegExp(rule.pattern, `g${rule.flags}`),
  issuer: rule.kind === "luhn" ? new RegExp(rule.issuerPrefix) : null,
}));

/** ASCII-only lower case, as the Rust engine (and the i flag without u) folds. */
function asciiLower(value: string): string {
  return value.replace(/[A-Z]/g, (c) => String.fromCharCode(c.charCodeAt(0) + 32));
}

/** Whether a field holds a secret: its value must never be captured, logged or mirrored. */
export function isSensitiveField(field: FieldAttributes): boolean {
  if (field.type && fieldTypes.has(asciiLower(field.type))) return true;
  const tokens = asciiLower(field.autocomplete ?? "").split(/[\t\n\f\r ]+/);
  if (tokens.some((token) => fieldAutocomplete.has(token))) return true;
  if (rules.fields.nameOrIdMatchesSecretName) {
    for (const value of [field.name, field.id]) if (value && secretName.test(value)) return true;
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

const isAsciiDigit = (char: string | undefined) => char !== undefined && char >= "0" && char <= "9";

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

const kept = (groups: (string | undefined)[], keep: number[]) => keep.map((g) => groups[g] ?? "").join("");

function applyRule(text: string, rule: TextRule, regex: RegExp, issuer: RegExp | null): string {
  return text.replace(regex, (match: string, ...rest: unknown[]) => {
    // replace() passes (match, ...groups, offset, input[, namedGroups]); offset is the first number.
    const offsetAt = rest.findIndex((v) => typeof v === "number");
    const groups = [match, ...(rest.slice(0, offsetAt) as (string | undefined)[])];
    const offset = rest[offsetAt] as number;
    const input = rest[offsetAt + 1] as string;
    switch (rule.kind) {
      case "regex":
        return kept(groups, rule.keep) + rule.separator + REPLACEMENT;
      case "named": {
        const raw = groups[rule.nameGroup] ?? "";
        const name = decodeName(raw, rule.decodeName);
        return secretName.test(name) ? kept(groups, rule.keep) + rule.wrap + REPLACEMENT + rule.wrap : match;
      }
      case "luhn": {
        const digits = (groups[rule.digitsGroup] ?? "").replace(/[^0-9]/g, "");
        // No lookaround in the dialect: a candidate followed by a digit is part of a longer run.
        const valid =
          !isAsciiDigit(input[offset + match.length]) &&
          digits.length >= rule.minDigits &&
          digits.length <= rule.maxDigits &&
          (issuer?.test(digits) ?? true) &&
          luhn(digits);
        return valid ? kept(groups, rule.keep) + REPLACEMENT : match;
      }
    }
  });
}

/** Replaces every secret the ruleset recognises in `text` with the replacement marker. */
export function redactText(text: string): string {
  let out = text;
  for (const { rule, regex, issuer } of textRules) out = applyRule(out, rule, regex, issuer);
  return out;
}

export const REDACTION_REPLACEMENT = REPLACEMENT;
