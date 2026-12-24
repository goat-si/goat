// Pure high-confidence API-key & secret-token isolation classifier for the composer.
// Reuses @goat2/secret-redaction/text (canonical rules.json engine) — zero ad-hoc regexes.
import { findSecretSpans } from "@goat2/secret-redaction/text";
import { looksRandom, scanPastedSecrets } from "@goat2/client/secret-paste";
import { createNameAllocator } from "@goat2/client/secret-pending-keys";
import { validateSecretName } from "../settings/secrets/types.ts";
import type { WebTranslationKey } from "../i18n/index.ts";

/**
 * Ordered high-confidence token, key, JWT, and PEM rules from packages/secret-redaction/rules.json.
 * PEM rules and provider-specific token prefixes sit ahead of generic `bearer-auth` so tokens
 * inside `Authorization: Bearer ghp_...` resolve to their specific rule and category.
 */
export const COMPOSER_SECRET_RULE_IDS: ReadonlyArray<string> = [
  "pem-private-key-block",
  "pem-private-key-header",
  "openai-style-key",
  "github-token",
  "github-pat",
  "gitlab-token",
  "xai-api-key",
  "google-api-key",
  "google-oauth-token",
  "slack-token",
  "goat-mcp-token",
  "goat-share-token",
  "aws-access-key",
  "stripe-key",
  "huggingface-token",
  "npm-token",
  "pypi-token",
  "groq-api-key",
  "perplexity-api-key",
  "linear-api-key",
  "jwt",
  "bearer-auth",
];

const MIN_BEARER_TOKEN_LENGTH = 16;

interface SecretRuleDescriptor {
  readonly categoryKey: WebTranslationKey;
  readonly namePrefix: string;
  readonly displayPrefix?: string;
}

const RULE_DESCRIPTORS: Readonly<Record<string, SecretRuleDescriptor>> = {
  "pem-private-key-block": {
    categoryKey: "composer.secretCategory.privateKey",
    namePrefix: "PRIVATE_KEY",
  },
  "pem-private-key-header": {
    categoryKey: "composer.secretCategory.privateKey",
    namePrefix: "PRIVATE_KEY",
  },
  "openai-style-key": {
    categoryKey: "composer.secretCategory.apiKey",
    namePrefix: "API_KEY",
    displayPrefix: "sk-",
  },
  "github-token": {
    categoryKey: "composer.secretCategory.githubToken",
    namePrefix: "GITHUB_TOKEN",
  },
  "github-pat": {
    categoryKey: "composer.secretCategory.githubToken",
    namePrefix: "GITHUB_PAT",
    displayPrefix: "github_pat_",
  },
  "gitlab-token": {
    categoryKey: "composer.secretCategory.gitlabToken",
    namePrefix: "GITLAB_TOKEN",
  },
  "xai-api-key": {
    categoryKey: "composer.secretCategory.apiKey",
    namePrefix: "XAI_API_KEY",
    displayPrefix: "xai-",
  },
  "google-api-key": {
    categoryKey: "composer.secretCategory.apiKey",
    namePrefix: "GOOGLE_API_KEY",
    displayPrefix: "AIza",
  },
  "google-oauth-token": {
    categoryKey: "composer.secretCategory.oauthToken",
    namePrefix: "GOOGLE_OAUTH_TOKEN",
    displayPrefix: "ya29.",
  },
  "slack-token": {
    categoryKey: "composer.secretCategory.slackToken",
    namePrefix: "SLACK_TOKEN",
  },
  "goat-mcp-token": {
    categoryKey: "composer.secretCategory.token",
    namePrefix: "GOAT_MCP_TOKEN",
    displayPrefix: "goat_mcp_",
  },
  "goat-share-token": {
    categoryKey: "composer.secretCategory.token",
    namePrefix: "GOAT_SHARE_TOKEN",
    displayPrefix: "g2s1.",
  },
  "aws-access-key": {
    categoryKey: "composer.secretCategory.awsKey",
    namePrefix: "AWS_ACCESS_KEY",
  },
  "stripe-key": {
    categoryKey: "composer.secretCategory.apiKey",
    namePrefix: "STRIPE_KEY",
  },
  "huggingface-token": {
    categoryKey: "composer.secretCategory.apiKey",
    namePrefix: "HF_TOKEN",
    displayPrefix: "hf_",
  },
  "npm-token": {
    categoryKey: "composer.secretCategory.token",
    namePrefix: "NPM_TOKEN",
    displayPrefix: "npm_",
  },
  "pypi-token": {
    categoryKey: "composer.secretCategory.token",
    namePrefix: "PYPI_TOKEN",
    displayPrefix: "pypi-",
  },
  "groq-api-key": {
    categoryKey: "composer.secretCategory.apiKey",
    namePrefix: "GROQ_API_KEY",
    displayPrefix: "gsk_",
  },
  "perplexity-api-key": {
    categoryKey: "composer.secretCategory.apiKey",
    namePrefix: "PERPLEXITY_API_KEY",
    displayPrefix: "pplx-",
  },
  "linear-api-key": {
    categoryKey: "composer.secretCategory.apiKey",
    namePrefix: "LINEAR_API_KEY",
    displayPrefix: "lin_api_",
  },
  jwt: {
    categoryKey: "composer.secretCategory.jwt",
    namePrefix: "JWT_TOKEN",
    displayPrefix: "eyJ",
  },
  "bearer-auth": {
    categoryKey: "composer.secretCategory.bearerToken",
    namePrefix: "BEARER_TOKEN",
  },
};

/** A `NAME=value` line whose value has no known key shape. Its preview shows no part of the value. */
const ENV_VALUE_RULE_ID = "env-value";
/** Rules whose matches are public by design inside a `NEXT_PUBLIC_` style variable. */
const PUBLIC_BY_DESIGN_RULE_IDS: ReadonlySet<string> = new Set(["google-api-key", "jwt"]);

/** Rules short enough to match ordinary names in code, such as a CSS class that starts with "sk-". */
const WORD_LIKE_RULE_IDS: ReadonlySet<string> = new Set(["openai-style-key", "huggingface-token"]);

const FALLBACK_DESCRIPTOR: SecretRuleDescriptor = {
  categoryKey: "composer.secretCategory.token",
  namePrefix: "SECRET_TOKEN",
};

/**
 * Formats a calm, non-reversible masked preview (e.g. `sk-••••1234`, `PEM •••• KEY`).
 * Never reveals the interior bytes of a credential or any bytes of a PEM private key.
 */
export function formatMaskedSecretPreview(rawValue: string, ruleId: string): string {
  if (ruleId === "pem-private-key-block" || ruleId === "pem-private-key-header") {
    return "PEM •••• KEY";
  }
  if (ruleId === ENV_VALUE_RULE_ID || rawValue.length < 12) {
    return "••••••••";
  }
  const descriptor = RULE_DESCRIPTORS[ruleId];
  const tail = rawValue.slice(-4);
  if (descriptor?.displayPrefix && rawValue.startsWith(descriptor.displayPrefix)) {
    const shortPrefix = descriptor.displayPrefix.length <= 5 ? descriptor.displayPrefix : `${descriptor.displayPrefix.slice(0, 4)}`;
    return `${shortPrefix}••••${tail}`;
  }
  const head = rawValue.slice(0, 4);
  const sepIdx = Math.max(head.indexOf("-"), head.indexOf("_"));
  const prefix = sepIdx >= 2 ? rawValue.slice(0, sepIdx + 1) : head.slice(0, 3);
  return `${prefix}••••${tail}`;
}

function sanitizeSuffixSegment(rawValue: string, ruleId: string): string {
  if (ruleId === "pem-private-key-block" || ruleId === "pem-private-key-header") {
    return "PEM";
  }
  const tail = rawValue.slice(-4).replace(/[^A-Za-z0-9]/g, "").toUpperCase();
  return tail.length >= 2 ? tail : "KEY";
}

function collectExistingPlaceholderNames(text: string | undefined, target: Set<string>): void {
  if (!text || !text.includes("[secret:")) return;
  let cursor = 0;
  while (cursor < text.length) {
    const start = text.indexOf("[secret:", cursor);
    if (start === -1) break;
    const end = text.indexOf("]", start + 8);
    if (end === -1) break;
    const name = text.slice(start + 8, end).trim();
    if (name.length > 0 && name.length <= 128) target.add(name);
    cursor = end + 1;
  }
}

export interface ExtractedComposerSecret {
  readonly ruleId: string;
  readonly categoryKey: WebTranslationKey;
  readonly suggestedName: string;
  /** Set when another key here already uses the name this one would have had. */
  readonly wantedName?: string | undefined;
  readonly maskedPreview: string;
  readonly placeholder: string;
  readonly rawValue: string;
}

export interface SecretIsolationResult {
  readonly redactedText: string;
  readonly extracted: ReadonlyArray<ExtractedComposerSecret>;
}

interface IsolationSpan {
  readonly start: number;
  readonly end: number;
  readonly ruleId: string;
  /** A name from the text or the provider, used as it is. Otherwise the rule's prefix and a suffix are used. */
  readonly name?: string;
}

/** Joins the shared redaction rules with the paste scanner. Overlapping matches become one that covers both, named after the longer. */
function findIsolationSpans(text: string): ReadonlyArray<IsolationSpan> {
  const scan = scanPastedSecrets(text);
  const spanKey = (start: number, end: number) => start + ":" + end;
  const publicSpans = new Set(scan.publicValues.map((value) => spanKey(value.start, value.end)));
  const isPublic = (start: number, end: number) => publicSpans.has(spanKey(start, end));
  const envNames = new Map(scan.secrets.map((item) => [spanKey(item.start, item.end), item.envName]));
  const ruleSpans = findSecretSpans(text, { ruleIds: COMPOSER_SECRET_RULE_IDS }).filter(
    (span) =>
      !(span.ruleId === "bearer-auth" && span.end - span.start < MIN_BEARER_TOKEN_LENGTH) &&
      !(PUBLIC_BY_DESIGN_RULE_IDS.has(span.ruleId) && isPublic(span.start, span.end)) &&
      !(WORD_LIKE_RULE_IDS.has(span.ruleId) && !looksRandom(text, span.start, span.end)),
  );
  const candidates: IsolationSpan[] = ruleSpans.map((span) => {
    const name = envNames.get(spanKey(span.start, span.end));
    return { start: span.start, end: span.end, ruleId: span.ruleId, ...(name ? { name } : {}) };
  });
  const covered = new Set(candidates.map((span) => spanKey(span.start, span.end)));
  for (const item of scan.secrets) {
    if (covered.has(spanKey(item.start, item.end))) continue;
    candidates.push({
      start: item.start,
      end: item.end,
      ruleId: item.kind === "env" ? ENV_VALUE_RULE_ID : item.kind,
      name: item.suggestedName,
    });
  }
  candidates.sort((a, b) => a.start - b.start || b.end - a.end);
  const spans: IsolationSpan[] = [];
  for (const span of candidates) {
    const last = spans[spans.length - 1];
    if (!last || span.start >= last.end) {
      spans.push(span);
      continue;
    }
    const longer = span.end - span.start > last.end - last.start ? span : last;
    spans[spans.length - 1] = { ...longer, start: last.start, end: Math.max(last.end, span.end) };
  }
  return spans;
}

/**
 * Detects high-confidence API keys / secret tokens in sanitized pasted text, replaces every match
 * with a deterministic non-secret `[secret:<NAME>]` placeholder, and returns the extracted secrets
 * for memory-only isolation.
 */
export function extractIsolatedSecrets(input: {
  readonly text: string;
  readonly existingNames?: ReadonlySet<string> | undefined;
  readonly existingDraftText?: string | undefined;
}): SecretIsolationResult {
  const { text, existingNames, existingDraftText } = input;
  if (text.length === 0) return { redactedText: text, extracted: [] };

  const spans = findIsolationSpans(text);
  if (spans.length === 0) return { redactedText: text, extracted: [] };

  const usedNames = new Set<string>(existingNames ?? []);
  collectExistingPlaceholderNames(existingDraftText, usedNames);
  collectExistingPlaceholderNames(text, usedNames);
  const allocateName = createNameAllocator(usedNames);

  const parts: string[] = [];
  const extracted: ExtractedComposerSecret[] = [];
  let cursor = 0;

  for (const span of spans) {
    const rawValue = text.slice(span.start, span.end);
    const descriptor = RULE_DESCRIPTORS[span.ruleId] ?? FALLBACK_DESCRIPTOR;
    const baseName = span.name ?? `${descriptor.namePrefix}_${sanitizeSuffixSegment(rawValue, span.ruleId)}`;
    const suggestedName = allocateName(validateSecretName(baseName) === null ? baseName : "SECRET_TOKEN");
    const placeholder = `[secret:${suggestedName}]`;

    parts.push(text.slice(cursor, span.start));
    parts.push(placeholder);
    cursor = span.end;

    extracted.push({
      ruleId: span.ruleId,
      categoryKey: descriptor.categoryKey,
      suggestedName,
      ...(suggestedName !== baseName && existingNames?.has(baseName) ? { wantedName: baseName } : {}),
      maskedPreview: formatMaskedSecretPreview(rawValue, span.ruleId),
      placeholder,
      rawValue,
    });
  }

  parts.push(text.slice(cursor));
  return {
    redactedText: parts.join(""),
    extracted,
  };
}
