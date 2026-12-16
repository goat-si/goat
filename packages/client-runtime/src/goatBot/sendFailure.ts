export const GOAT_BOT_CONNECTION_LOST = "Lost connection to the computer.";

/** Convert an attempt failure to a single safe line for display. */
export function goatBotSendFailureReason(error: unknown): string | null {
  if (typeof error === "object" && error !== null && "name" in error && error.name === "AbortError")
    return null;
  let raw: unknown = error;
  if (typeof error === "object" && error !== null) {
    const value = error as { message?: unknown; detail?: unknown; reason?: unknown };
    raw = [value.message, value.detail, value.reason].find((item) => typeof item === "string");
  }
  if (typeof raw !== "string") return null;
  const line = raw
    .split(/\r?\n/)
    .find((part) => part.trim().length > 0)
    ?.trim();
  if (!line || /^(?:aborterror\b|.*\binterrupt(?:ed|ion)?\b)/i.test(line)) return null;
  if (
    /network request failed|failed to fetch|load failed|econnrefused|econnreset|etimedout|enotfound|eai_again|socket hang up|websocket.*closed|connection (?:was )?(?:closed|lost|reset)/i.test(
      line,
    )
  )
    return GOAT_BOT_CONNECTION_LOST;
  if (
    /^(?:\[object [^\]]+\]|at\s+.+\(?[^\s]+:\d+:\d+\)?|(?:TypeError|ReferenceError|SyntaxError|RangeError|URIError):|JSON Parse error|Unexpected token .* in JSON|Unexpected end of JSON|<!doctype html|<html)/i.test(
      line,
    )
  )
    return null;
  const safe = line
    .replace(/^Error:\s*/i, "")
    .replace(/\s+/g, " ")
    .replace(/\bBearer\s+[^\s,;]+/gi, "Bearer [redacted]")
    .replace(/\b(?:sk-|pk-|ghp_|gho_|ghs_|github_pat_|xox[abpr]-)[A-Za-z0-9_-]+/gi, "[redacted]")
    .replace(/\b(token|key|secret|password|auth)=([^\s&#;]+)/gi, "$1=[redacted]")
    .replace(/\b([a-z][a-z0-9+.-]*:\/\/)[^\s/@]+:[^\s/@]+@/gi, "$1")
    .replace(/\b[A-Za-z0-9+/_=-]{32,}\b/g, (token) =>
      /[A-Za-z]/.test(token) && /\d/.test(token) ? "[redacted]" : token,
    )
    .replace(/\/(?:Users|home)\/[^/\s]+|[A-Za-z]:\\Users\\[^\\\s]+/g, "~")
    .trim();
  return safe ? (safe.length > 160 ? `${safe.slice(0, 159)}…` : safe) : null;
}
