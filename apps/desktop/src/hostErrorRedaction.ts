// Redacts and bounds a single host stderr diagnostic line before it is stored in HostState,
// logged, or forwarded to the renderer endpoint when the host fails to start.
import { redactDiagnosticText, redactText } from "@goat2/secret-redaction";

const MAX_ERROR_LINE_CHARS = 240;
const CONTROL_CHARS = /[\u0000-\u001f\u007f-\u009f]/gu;
const BEARER_PATTERN = /\bBearer\s+[^\s"',;]+/giu;
const SK_KEY_PATTERN = /\bsk-[A-Za-z0-9_.-]{8,}\b/gu;
const QUERY_SECRET_PATTERN = /([?&;,\s](?:token|access_token|refresh_token|id_token|api_key|apikey|secret|auth|password)=)[^\s&"',;]+/giu;

export function sanitizeHostErrorLine(
  rawLine: string,
  activeToken?: string | null,
): string | null {
  const cleaned = rawLine.replace(CONTROL_CHARS, " ").replace(/\s+/gu, " ").trim();
  if (cleaned.length === 0) return null;
  let redacted = redactDiagnosticText(redactText(cleaned));
  if (activeToken && activeToken.length > 0 && redacted.includes(activeToken)) {
    redacted = redacted.split(activeToken).join("[REDACTED]");
  }
  redacted = redacted
    .replace(BEARER_PATTERN, "Bearer [REDACTED]")
    .replace(SK_KEY_PATTERN, "[REDACTED]")
    .replace(QUERY_SECRET_PATTERN, "$1[REDACTED]");
  if (redacted.length > MAX_ERROR_LINE_CHARS) {
    redacted = `${redacted.slice(0, MAX_ERROR_LINE_CHARS - 1).trimEnd()}…`;
  }
  return redacted.length > 0 ? redacted : null;
}

export interface HostStartWatchOptions {
  readonly stderr: NodeJS.ReadableStream | null;
  readonly earlyChunks: readonly string[];
  readonly isCurrent: () => boolean;
  readonly activeToken: () => string | null;
  readonly onError: (line: string) => void;
  readonly readyTimeoutMs: number;
  readonly onTimeout: (fallbackReason: string) => void;
}

export function attachHostStartWatch(opts: HostStartWatchOptions): () => void {
  let pending = "";
  const emitLine = (text: string) => {
    if (!opts.isCurrent()) return;
    const sanitized = sanitizeHostErrorLine(text, opts.activeToken());
    if (sanitized !== null) opts.onError(sanitized);
  };
  const push = (text: string) => {
    if (!opts.isCurrent()) return;
    pending += text;
    let nl = pending.indexOf("\n");
    while (nl !== -1) {
      emitLine(pending.slice(0, nl));
      pending = pending.slice(nl + 1);
      nl = pending.indexOf("\n");
    }
    if (pending.length > 4096) pending = pending.slice(-1024);
  };
  for (const chunk of opts.earlyChunks) push(chunk);
  if (opts.stderr !== null) {
    opts.stderr.on("data", (chunk: Buffer | string) => push(typeof chunk === "string" ? chunk : chunk.toString("utf8")));
    opts.stderr.once("end", () => {
      if (pending.length > 0) emitLine(pending);
      pending = "";
    });
  }
  let timer: ReturnType<typeof setTimeout> | null = null;
  if (opts.readyTimeoutMs > 0) {
    timer = setTimeout(() => {
      timer = null;
      if (!opts.isCurrent()) return;
      opts.onTimeout(`Host did not become ready within ${Math.max(1, Math.round(opts.readyTimeoutMs / 1000))}s`);
    }, opts.readyTimeoutMs);
  }
  return () => {
    if (timer !== null) {
      clearTimeout(timer);
      timer = null;
    }
  };
}
