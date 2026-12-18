const TITLE_MAX_CHARS = 60;
const HOST_MAX_CHARS = 40;
const REASON_MAX_CHARS = 80;

function asRecord(value: unknown): Record<string, unknown> | undefined {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : undefined;
}

function compactText(value: unknown, maxChars: number): string | undefined {
  if (typeof value !== "string") return undefined;
  const normalized = value.replace(/\s+/gu, " ").trim();
  if (normalized.length === 0) return undefined;
  return normalized.length > maxChars ? `${normalized.slice(0, maxChars - 1)}…` : normalized;
}

function unframeToolOutput(text: string): string {
  const newline = text.indexOf("\n");
  if (newline < 0) return text;
  const header =
    /^<untrusted_tool_output_([0-9a-f]{12}) tool="[A-Za-z0-9_.:-]{1,96}">$/.exec(
      text.slice(0, newline),
    );
  if (!header) return text;
  const close = `\n</untrusted_tool_output_${header[1]}>`;
  if (!text.endsWith(close)) return text;
  const body = text.slice(newline + 1, -close.length);
  return body.startsWith("[SECURITY NOTICE:") ? body.slice(body.indexOf("\n") + 1) : body;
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

function extractErrorReason(value: unknown, depth = 0): string | undefined {
  if (depth > 4 || value === null || value === undefined) return undefined;
  if (typeof value === "string") {
    const body = unframeToolOutput(value).trim();
    if (body.length === 0) return undefined;
    try {
      const parsed: unknown = JSON.parse(body);
      const fromParsed = extractErrorReason(parsed, depth + 1);
      if (fromParsed !== undefined) return fromParsed;
    } catch {
      return compactText(body, REASON_MAX_CHARS);
    }
    return undefined;
  }
  if (Array.isArray(value)) {
    for (const block of value) {
      const record = asRecord(block);
      const text = record?.text ?? asRecord(record?.content)?.text;
      const reason = extractErrorReason(asRecord(text)?.text ?? text, depth + 1);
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
    compactText(record.message, REASON_MAX_CHARS);
  if (direct !== undefined) return direct;
  const nested = record.structuredContent ?? record.content;
  if (nested !== undefined) {
    return extractErrorReason(nested, depth + 1);
  }
  return undefined;
}

/**
 * Readable one-line label for a failed `thread.launch` work-log row across Web, Desktop, and Mobile,
 * naming the requested title, target host, and concise failure reason when present.
 */
export function formatThreadLaunchFailureLabel(
  input: unknown,
  output: unknown,
  detail?: string,
): string {
  const args = extractInputRecord(input);
  const title = compactText(args?.title, TITLE_MAX_CHARS);
  const host = compactText(args?.host, HOST_MAX_CHARS);
  const reason = extractErrorReason(output) ?? compactText(detail, REASON_MAX_CHARS);
  const subject = title !== undefined ? `"${title}"` : "a project thread";
  const target = host !== undefined ? `${subject} on ${host}` : subject;
  return reason !== undefined ? `Failed to launch ${target}: ${reason}` : `Failed to launch ${target}`;
}
