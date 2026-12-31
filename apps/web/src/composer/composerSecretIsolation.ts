// Finds keys in composer text that are certain to be keys, with the shared redaction rules and the paste scanner.
import { findSecretSpans } from "@goat2/secret-redaction/text";
import { looksRandom, scanPastedSecrets } from "@goat2/client/secret-paste";
import { createNameAllocator, isValidPendingKeyName } from "@goat2/client/secret-names";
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
  if (rawValue.length < 12) {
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

/** One key and where it stands in the text. Holds the value, so it never goes into component state. */
export interface ComposerSecretMatch {
  readonly start: number;
  readonly end: number;
  readonly ruleId: string;
  readonly categoryKey: WebTranslationKey;
  readonly suggestedName: string;
  readonly maskedPreview: string;
  readonly rawValue: string;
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
    // A NAME=value line without a known key shape is ordinary text here: guessing turned "d=..." into a secret.
    if (item.kind === "env" || covered.has(spanKey(item.start, item.end))) continue;
    candidates.push({ start: item.start, end: item.end, ruleId: item.kind, name: item.suggestedName });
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

/** The keys in the text, in order. The same value gets one name wherever it stands. */
export function findComposerSecrets(text: string): ReadonlyArray<ComposerSecretMatch> {
  const allocateName = createNameAllocator([]);
  const names = new Map<string, string>();
  return findIsolationSpans(text).map((span) => {
    const rawValue = text.slice(span.start, span.end);
    const descriptor = RULE_DESCRIPTORS[span.ruleId] ?? FALLBACK_DESCRIPTOR;
    const wanted = span.name ?? descriptor.namePrefix + "_" + sanitizeSuffixSegment(rawValue, span.ruleId);
    const suggestedName = names.get(rawValue) ?? allocateName(validateSecretName(wanted) === null ? wanted : "SECRET_TOKEN");
    names.set(rawValue, suggestedName);
    return {
      start: span.start,
      end: span.end,
      ruleId: span.ruleId,
      categoryKey: descriptor.categoryKey,
      suggestedName,
      maskedPreview: formatMaskedSecretPreview(rawValue, span.ruleId),
      rawValue,
    };
  });
}

/** A name that the agent may read: it is no key, holds none, and is no part of the value that it stands for. */
export function isSafeSecretName(name: string, values: ReadonlyArray<string>): boolean {
  return isValidPendingKeyName(name) && findComposerSecrets(name).length === 0 && !values.some((value) => name.includes(value) || (name.length >= 8 && value.includes(name)));
}
