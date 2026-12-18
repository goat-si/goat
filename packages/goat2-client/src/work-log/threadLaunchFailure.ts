const TITLE_MAX_CHARS = 60;
const HOST_MAX_CHARS = 40;
const REASON_MAX_CHARS = 80;

const UNTRUSTED_FRAME_PREFIX = "<untrusted_tool_output_";

const SECRET_PATTERNS: ReadonlyArray<readonly [RegExp, string]> = [
  [/\b(Bearer|Basic)\s+[A-Za-z0-9._~+/=-]{8,}/giu, "$1 [REDACTED]"],
  [/([a-z][a-z0-9+.-]*:\/\/[^/\s:@]+:)[^@\s/]+(@)/giu, "$1[REDACTED]$2"],
  [/\b(?:sk-[A-Za-z0-9_-]{12,}|gh[pousr]_[A-Za-z0-9]{16,}|github_pat_[A-Za-z0-9_]{20,}|xox[baprs]-[A-Za-z0-9-]{10,}|AIza[0-9A-Za-z_-]{20,}|AKIA[0-9A-Z]{16})\b/gu, "[REDACTED]"],
];

function asRecord(value: unknown): Record<string, unknown> | undefined {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : undefined;
}

function redactInlineSecrets(text: string): string {
  let out = text;
  for (const [pattern, replacement] of SECRET_PATTERNS) {
    out = out.replace(pattern, replacement);
  }
  return out;
}

function compactText(value: unknown, maxChars: number): string | undefined {
  if (typeof value !== "string") return undefined;
  const normalized = redactInlineSecrets(value.replace(/\s+/gu, " ").trim());
  if (normalized.length === 0) return undefined;
  return normalized.length > maxChars ? `${normalized.slice(0, maxChars - 1)}…` : normalized;
}

/**
 * Unwraps a validated untrusted-tool-output frame. Returns `null` when a string looks like a
 * malformed or truncated frame so raw framing markup is never displayed in the summary row.
 */
function unframeToolOutput(text: string): string | null {
  const trimmed = text.trim();
  if (!trimmed.startsWith(UNTRUSTED_FRAME_PREFIX)) return trimmed;
  const newline = trimmed.indexOf("\n");
  if (newline < 0) return null;
  const header =
    /^<untrusted_tool_output_([0-9a-f]{12}) tool="[A-Za-z0-9_.:-]{1,96}">$/.exec(
      trimmed.slice(0, newline),
    );
  if (!header) return null;
  const close = `\n</untrusted_tool_output_${header[1]}>`;
  if (!trimmed.endsWith(close)) return null;
  const body = trimmed.slice(newline + 1, -close.length);
  return (body.startsWith("[SECURITY NOTICE:") ? body.slice(body.indexOf("\n") + 1) : body).trim();
}

function extractInputRecord(value: unknown): Record<string, unknown> | undefined {
  const record = asRecord(value);
  if (!record) return undefined;
  // Historical Cursor items retain the MCP { toolName, args } envelope.
  if (typeof record.toolName === "string") {
    return asRecord(record.args) ?? record;
  }
  return record;
}

function isErrorRecord(record: Record<string, unknown>): boolean {
  return (
    record.isError === true ||
    record.is_error === true ||
    record.status === "error" ||
    record.error != null ||
    (typeof record._tag === "string" && /(?:Error|Failure)$/.test(record._tag))
  );
}

function extractStructuredReason(value: unknown, depth = 0): string | undefined {
  if (depth > 4 || value === null || value === undefined) return undefined;
  if (typeof value === "string") {
    const body = unframeToolOutput(value);
    if (body === null || body.length === 0) return undefined;
    try {
      return extractStructuredReason(JSON.parse(body), depth + 1);
    } catch {
      return undefined;
    }
  }
  if (Array.isArray(value)) {
    for (const block of value) {
      const record = asRecord(block);
      const text = record?.text ?? asRecord(record?.content)?.text;
      const reason = extractStructuredReason(asRecord(text)?.text ?? text, depth + 1);
      if (reason !== undefined) return reason;
    }
    return undefined;
  }
  const record = asRecord(value);
  if (!record) return undefined;
  const errorObj = asRecord(record.error);
  const direct =
    compactText(errorObj?.message, REASON_MAX_CHARS) ??
    compactText(errorObj?.reason, REASON_MAX_CHARS) ??
    compactText(record.error, REASON_MAX_CHARS) ??
    (isErrorRecord(record) ? compactText(record.message, REASON_MAX_CHARS) : undefined);
  if (direct !== undefined) return direct;
  const nested = record.structuredContent ?? record.content;
  if (nested !== undefined) {
    return extractStructuredReason(nested, depth + 1);
  }
  return undefined;
}

function extractPlainTextReason(value: unknown, depth = 0): string | undefined {
  if (depth > 4 || value === null || value === undefined) return undefined;
  if (typeof value === "string") {
    const body = unframeToolOutput(value);
    if (body === null || body.length === 0) return undefined;
    try {
      // Valid JSON without an error payload should not be dumped verbatim into the collapsed row.
      JSON.parse(body);
      return undefined;
    } catch {
      return compactText(body, REASON_MAX_CHARS);
    }
  }
  if (Array.isArray(value)) {
    for (const block of value) {
      const record = asRecord(block);
      const text = record?.text ?? asRecord(record?.content)?.text;
      const reason = extractPlainTextReason(asRecord(text)?.text ?? text, depth + 1);
      if (reason !== undefined) return reason;
    }
    return undefined;
  }
  const record = asRecord(value);
  if (!record) return undefined;
  const nested = record.structuredContent ?? record.content;
  return nested !== undefined ? extractPlainTextReason(nested, depth + 1) : undefined;
}

/**
 * Readable one-line label for a failed `thread.launch` work-log row across Web, Desktop, and Mobile,
 * naming the requested title, target host, and concise redacted failure reason when present.
 */
export function formatThreadLaunchFailureLabel(input: unknown, output: unknown): string {
  const args = extractInputRecord(input);
  const title = compactText(args?.title, TITLE_MAX_CHARS);
  const host = compactText(args?.host, HOST_MAX_CHARS);
  const reason = extractStructuredReason(output) ?? extractPlainTextReason(output);
  const subject = title !== undefined ? `"${title}"` : "a project thread";
  const target = host !== undefined ? `${subject} on ${host}` : subject;
  return reason !== undefined ? `Failed to launch ${target}: ${reason}` : `Failed to launch ${target}`;
}
