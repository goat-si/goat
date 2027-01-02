// Lightweight text-only span lookup entrypoint (`@goat2/secret-redaction/text`).
// Reuses the canonical rules.json engine without pulling browser evaluateGuard or pageWitness into web bundles.
import rules from "../rules.json" with { type: "json" };
import {
  canMatchExposedBoundary,
  collectRuleSpans,
  type CompiledRule,
  type SecretTextSpan,
  type SnapshotHelpers,
  type TextRule,
} from "./spans.ts";

export type { SecretTextSpan };

export interface FindSecretSpansOptions {
  /**
   * Ordered rule IDs from `rules.json` to evaluate. Earlier IDs win when two rules match the same
   * start offset (so specific token prefixes can take priority ahead of generic `bearer-auth`).
   * Omit to evaluate all non-card rules from `rules.json` in canonical order.
   */
  readonly ruleIds?: ReadonlyArray<string> | undefined;
}

const secretName = new RegExp(rules.secretName.pattern, rules.secretName.flags);
const exemptNumericTokenName = new RegExp(rules.exemptNumericTokenName.pattern, rules.exemptNumericTokenName.flags);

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

function decodePercentAscii(value: string): string {
  return value.replace(/%([0-7][0-9A-Fa-f])/g, (_, hex: string) => String.fromCharCode(parseInt(hex, 16)));
}

function decodeJsonAscii(value: string): string {
  return value.replace(
    /\\(?:u([0-9A-Fa-f]{4})|(["\\/bfnrt]))/g,
    (whole, hex: string | undefined, simple: string | undefined) => {
      if (hex !== undefined) {
        const code = parseInt(hex, 16);
        return code < 0x80 ? String.fromCharCode(code) : "\uFFFD";
      }
      return simple !== undefined ? (JSON_SIMPLE_ESCAPES[simple] ?? whole) : whole;
    },
  );
}

function decodeName(raw: string, how: "percent-ascii" | "json-ascii" | undefined): string {
  if (how === "percent-ascii") return decodePercentAscii(raw);
  if (how === "json-ascii") return decodeJsonAscii(raw);
  return raw;
}

const compiledTextRules: CompiledRule[] = (rules.text as TextRule[])
  .filter((rule) => rule.kind !== "luhn")
  .map((rule) => ({
    rule,
    regex: new RegExp(rule.pattern, `g${rule.flags}`),
    anchoredRegex: canMatchExposedBoundary(rule) ? new RegExp(rule.pattern, `y${rule.flags}`) : null,
    issuer: null,
    notFollowedBy: rule.kind !== "named" && rule.notFollowedBy ? new RegExp(`(?:${rule.notFollowedBy})`, "y") : null,
    followedBy: rule.kind === "regex" && rule.followedBy ? new RegExp(`(?:${rule.followedBy})`, "y") : null,
  }));

const ruleById = new Map<string, CompiledRule>(compiledTextRules.map((compiled) => [compiled.rule.id, compiled]));

const spanHelpers: SnapshotHelpers = {
  replacement: rules.replacement,
  secretName,
  exemptNumericTokenName,
  decodeName,
  collectCardsInSlice: () => undefined,
  collectExposedCardAtStart: () => undefined,
};

/**
 * Finds non-overlapping secret spans in `text` using GOAT 2's canonical `rules.json` ruleset.
 */
export function findSecretSpans(text: string, options?: FindSecretSpansOptions): ReadonlyArray<SecretTextSpan> {
  if (text.length === 0) return [];
  const selected = options?.ruleIds
    ? options.ruleIds
        .map((id) => ruleById.get(id))
        .filter((compiled): compiled is CompiledRule => compiled !== undefined)
    : compiledTextRules;
  if (selected.length === 0) return [];
  return collectRuleSpans(text, selected, spanHelpers);
}
