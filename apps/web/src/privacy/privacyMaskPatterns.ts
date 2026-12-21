// Pure linear-time sensitive-pattern scanner for non-destructive CSS.highlights Privacy Masking.
// Covers 4 categories: (1) tokens/keys via @goat2/secret-redaction/text, (2) emails,
// (3) home directory paths, and (4) IPv4 / private hostnames / SSH user@host targets.
// Every regex below uses disjoint character classes and bounded repetitions (linear time, zero backtracking).
import { findSecretSpans } from "@goat2/secret-redaction/text";

export interface PrivacyMaskSpan {
  readonly start: number;
  readonly end: number;
}

const PRIVACY_SECRET_RULE_IDS: ReadonlyArray<string> = [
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
  "url-userinfo",
];

// Email: disjoint dot-separated domain labels, avoids @scope/pkg paths.
const EMAIL_RE = /[A-Za-z0-9._%+-]{1,64}@[A-Za-z0-9-]{1,63}(?:\.[A-Za-z0-9-]{1,63}){0,6}\.[A-Za-z]{2,24}/g;

// POSIX home directory paths: /Users/<name>[/...] or /home/<name>[/...]
const POSIX_HOME_PATH_RE = /(?:\/Users\/|\/home\/)[A-Za-z0-9._-]{1,64}(?:\/[^\s"'`<>|;,)(\]}]{1,256})?/g;

// Windows home directory paths: C:\Users\<name>[\...]
const WIN_HOME_PATH_RE = /[A-Za-z]:\\Users\\[A-Za-z0-9._-]{1,64}(?:\\[^\s"'`<>|;,)(\]}]{1,256})?/g;

// Tilde home paths with a concrete path segment (never bare ~/ in prose).
const TILDE_HOME_PATH_RE = /(?:^|[\s"'`(=:])(~\/[A-Za-z0-9._-][^\s"'`<>|;,)(\]}]{0,256})/g;

// IPv4 address (with optional :port); octet bounds & surrounding chars checked in JS to avoid semver false positives.
const IPV4_RE = /(?:^|[^0-9A-Za-z._-])(\d{1,3}\.\d{1,3}\.\d{1,3}\.\d{1,3}(?::\d{1,5})?)/g;

// Private / internal / tailnet hostnames (disjoint dot-separated labels).
const PRIVATE_HOST_RE =
  /[A-Za-z0-9-]{1,63}(?:\.[A-Za-z0-9-]{1,63}){0,6}\.(?:local|internal|corp|lan|home|intranet|private|ts\.net)\b/gi;

// Explicit SSH / SCP / rsync user@host targets and ssh:// URLs.
const SSH_URL_RE = /ssh:\/\/[^\s"'`<>|;,)(\]}]{1,256}/gi;
const SSH_TARGET_RE = /\b(?:ssh|scp|rsync)[ \t]+([A-Za-z0-9._-]{1,64}@[A-Za-z0-9-]{1,63}(?:\.[A-Za-z0-9-]{1,63}){0,6})/g;

function isWordBoundaryChar(ch: string): boolean {
  if (ch.length === 0) return false;
  const code = ch.charCodeAt(0);
  return (
    (code >= 48 && code <= 57) ||
    (code >= 65 && code <= 90) ||
    (code >= 97 && code <= 122) ||
    code === 46 ||
    code === 45 ||
    code === 95
  );
}

function isEmailLocalChar(ch: string): boolean {
  if (ch.length === 0) return false;
  return /[A-Za-z0-9._%+-]/.test(ch);
}

function isValidIpv4Match(candidate: string): boolean {
  const colonIdx = candidate.indexOf(":");
  const host = colonIdx === -1 ? candidate : candidate.slice(0, colonIdx);
  if (colonIdx !== -1) {
    const port = Number(candidate.slice(colonIdx + 1));
    if (!Number.isInteger(port) || port < 1 || port > 65535) return false;
  }
  const octets = host.split(".");
  if (octets.length !== 4) return false;
  for (const part of octets) {
    if (part.length === 0 || (part.length > 1 && part.charCodeAt(0) === 48)) return false;
    const value = Number(part);
    if (!Number.isInteger(value) || value < 0 || value > 255) return false;
  }
  return true;
}

function mergeSpans(spans: PrivacyMaskSpan[]): ReadonlyArray<PrivacyMaskSpan> {
  if (spans.length <= 1) return spans;
  spans.sort((a, b) => a.start - b.start || b.end - a.end);
  const merged: PrivacyMaskSpan[] = [];
  for (const span of spans) {
    const prev = merged[merged.length - 1];
    if (prev && span.start <= prev.end) {
      if (span.end > prev.end) {
        merged[merged.length - 1] = { start: prev.start, end: span.end };
      }
      continue;
    }
    merged.push(span);
  }
  return merged;
}

/**
 * Returns sorted, non-overlapping sensitive ranges in `text` for non-destructive CSS Custom Highlight masking.
 */
export function findPrivacyMaskSpans(text: string): ReadonlyArray<PrivacyMaskSpan> {
  if (text.length < 4) return [];
  const spans: PrivacyMaskSpan[] = [];

  // 1. High-confidence tokens, API keys, JWTs, PEM blocks, Bearer auth, URL userinfo.
  const secretSpans = findSecretSpans(text, { ruleIds: PRIVACY_SECRET_RULE_IDS });
  for (const span of secretSpans) {
    if (span.ruleId === "bearer-auth" && span.end - span.start < 12) continue;
    spans.push({ start: span.start, end: span.end });
  }

  // 2. Emails (skip npm @scope/pkg and invalid boundaries).
  if (text.includes("@")) {
    EMAIL_RE.lastIndex = 0;
    let match: RegExpExecArray | null;
    while ((match = EMAIL_RE.exec(text)) !== null) {
      const start = match.index;
      const end = start + match[0].length;
      if (start > 0 && isEmailLocalChar(text.charAt(start - 1))) continue;
      if (end < text.length && isWordBoundaryChar(text.charAt(end))) continue;
      spans.push({ start, end });
    }
  }

  // 3. Home directory paths (POSIX /Users/, /home/, Windows C:\Users\, ~/segment).
  if (text.includes("/Users/") || text.includes("/home/")) {
    POSIX_HOME_PATH_RE.lastIndex = 0;
    let match: RegExpExecArray | null;
    while ((match = POSIX_HOME_PATH_RE.exec(text)) !== null) {
      const start = match.index;
      if (start > 0 && /[A-Za-z0-9._-]/.test(text.charAt(start - 1))) continue;
      spans.push({ start, end: start + match[0].length });
    }
  }
  if (text.includes("\\Users\\")) {
    WIN_HOME_PATH_RE.lastIndex = 0;
    let match: RegExpExecArray | null;
    while ((match = WIN_HOME_PATH_RE.exec(text)) !== null) {
      spans.push({ start: match.index, end: match.index + match[0].length });
    }
  }
  if (text.includes("~/")) {
    TILDE_HOME_PATH_RE.lastIndex = 0;
    let match: RegExpExecArray | null;
    while ((match = TILDE_HOME_PATH_RE.exec(text)) !== null) {
      const group = match[1];
      if (!group) continue;
      const start = match.index + match[0].length - group.length;
      spans.push({ start, end: start + group.length });
    }
  }

  // 4. IPv4 addresses & private/internal hostnames & SSH user@host targets.
  if (text.includes(".")) {
    IPV4_RE.lastIndex = 0;
    let match: RegExpExecArray | null;
    while ((match = IPV4_RE.exec(text)) !== null) {
      const candidate = match[1];
      if (!candidate) continue;
      const start = match.index + match[0].length - candidate.length;
      const end = start + candidate.length;
      if (end < text.length && isWordBoundaryChar(text.charAt(end))) continue;
      if (isValidIpv4Match(candidate)) {
        spans.push({ start, end });
      }
    }

    PRIVATE_HOST_RE.lastIndex = 0;
    while ((match = PRIVATE_HOST_RE.exec(text)) !== null) {
      const start = match.index;
      const end = start + match[0].length;
      if (start > 0 && isWordBoundaryChar(text.charAt(start - 1))) continue;
      if (end < text.length && isWordBoundaryChar(text.charAt(end))) continue;
      spans.push({ start, end });
    }
  }

  if (text.includes("ssh://") || text.includes("SSH://")) {
    SSH_URL_RE.lastIndex = 0;
    let match: RegExpExecArray | null;
    while ((match = SSH_URL_RE.exec(text)) !== null) {
      spans.push({ start: match.index, end: match.index + match[0].length });
    }
  }
  if (text.includes("@")) {
    SSH_TARGET_RE.lastIndex = 0;
    let match: RegExpExecArray | null;
    while ((match = SSH_TARGET_RE.exec(text)) !== null) {
      const target = match[1];
      if (!target) continue;
      const start = match.index + match[0].length - target.length;
      spans.push({ start, end: start + target.length });
    }
  }

  return mergeSpans(spans);
}
