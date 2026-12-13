/**
 * Sanitizes raw JS/transport/protocol dumps for Settings error banners while preserving
 * clean, actionable host/domain error sentences (such as PR #5937 host refusal messages
 * and Computer Use host explanations).
 *
 * Callers handling bot/channel errors MUST still run `redactBotChannelSecrets(...)` first:
 *   `formatSettingsError(redactBotChannelSecrets(raw), fallback)`
 */
const RAW_TECHNICAL_DUMP_PATTERN =
  /(?:^|\b)(?:TypeError|ReferenceError|SyntaxError|RangeError|URIError|AbortError|FetchError):|(?:JSON\s+Parse\s+error|Unexpected\s+token\s+.+\s+in\s+JSON|Unexpected\s+end\s+of\s+JSON|ECONNREFUSED|ECONNRESET|ENOTFOUND|ETIMEDOUT|EAI_AGAIN|Network\s+request\s+failed|Failed\s+to\s+fetch|Load\s+failed|Malformed\s+[\w\s-]+\s+response\s+from\s+host)|<!doctype\s+html|<html[\s>]/i;

const STACK_FRAME_LINE_PATTERN = /^\s*at\s+\S+\s+\(.+:\d+:\d+\)/m;

const RAW_OBJECT_STRING_PATTERN = /^\[object\s+\w+\]$/;

export function formatSettingsError(error: unknown, fallback: string): string {
  const raw =
    typeof error === "string"
      ? error
      : error instanceof Error
        ? error.message
        : typeof error === "object" &&
            error !== null &&
            "message" in error &&
            typeof (error as { readonly message?: unknown }).message === "string"
          ? (error as { readonly message: string }).message
          : "";
  const trimmed = raw.trim();
  if (!trimmed) return fallback;
  if (RAW_OBJECT_STRING_PATTERN.test(trimmed)) return fallback;
  // Strip trailing JS stack frames if a message has an embedded stack.
  const candidate = STACK_FRAME_LINE_PATTERN.test(trimmed)
    ? (trimmed.split(/\r?\n/)[0]?.trim() ?? "")
    : trimmed;
  if (!candidate) return fallback;
  if (STACK_FRAME_LINE_PATTERN.test(candidate)) return fallback;
  if (RAW_TECHNICAL_DUMP_PATTERN.test(candidate)) return fallback;
  return candidate;
}
