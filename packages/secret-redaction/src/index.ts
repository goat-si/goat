// The single secret redaction engine for TypeScript (lane P3-V). All rules live in rules.json;
// this file only interprets them. crates/goat2-host/src/secrets/redact.rs interprets the same
// file, and both must pass fixtures.json (see test/fixtures.test.ts and the Rust tests).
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
  | { id: string; kind: "named"; pattern: string; flags: string; nameGroup: number; keep: number[]; wrap: string }
  | { id: string; kind: "luhn"; pattern: string; flags: string; keep: number[]; digitsGroup: number; minDigits: number; maxDigits: number };

const REPLACEMENT: string = rules.replacement;
const fieldTypes = new Set(rules.fields.types.map((t) => t.toLowerCase()));
const fieldAutocomplete = new Set(rules.fields.autocomplete.map((t) => t.toLowerCase()));
const secretName = new RegExp(rules.secretName.pattern, rules.secretName.flags);
const textRules = (rules.text as TextRule[]).map((rule) => ({
  rule,
  regex: new RegExp(rule.pattern, `g${rule.flags}`),
}));

/** Whether a field holds a secret: its value must never be captured, logged or mirrored. */
export function isSensitiveField(field: FieldAttributes): boolean {
  if (field.type && fieldTypes.has(field.type.toLowerCase())) return true;
  const tokens = (field.autocomplete ?? "").toLowerCase().split(/[\t\n\f\r ]+/);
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

/** Replaces every secret the ruleset recognises in `text` with the replacement marker. */
export function redactText(text: string): string {
  let out = text;
  for (const { rule, regex } of textRules) {
    out = out.replace(regex, (match: string, ...rest: unknown[]) => {
      const groups = [match, ...(rest.filter((v) => typeof v === "string" || v === undefined) as (string | undefined)[])];
      switch (rule.kind) {
        case "regex":
          return kept(groups, rule.keep) + rule.separator + REPLACEMENT;
        case "named":
          return secretName.test(groups[rule.nameGroup] ?? "")
            ? kept(groups, rule.keep) + rule.wrap + REPLACEMENT + rule.wrap
            : match;
        case "luhn": {
          const digits = (groups[rule.digitsGroup] ?? "").replace(/[ -]/g, "");
          const valid = digits.length >= rule.minDigits && digits.length <= rule.maxDigits && luhn(digits);
          return valid ? kept(groups, rule.keep) + REPLACEMENT : match;
        }
      }
    });
  }
  return out;
}

export const REDACTION_REPLACEMENT = REPLACEMENT;
