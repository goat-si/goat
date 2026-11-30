// Adapted from apps/desktop/src/updates/updateFailures.ts:30-109 @ 916b5ccc1b2.
export class UpdaterRequestStalledError extends Error {}
function errorTag(cause: unknown): string {
  if (cause instanceof Error) return cause.name;
  if (cause === null) return "null";
  return typeof cause;
}

function redactMessage(message: string): string {
  return (message.split(/[\r\n]/, 1)[0] ?? "")
    .replace(/\b(?:https?|file):\/\/[^\s"'<>]+/gi, "[redacted URL]")
    .replace(/\b(?:Bearer|Basic)\s+[^\s,;]+/gi, "[redacted credential]")
    .replace(
      /\b(?:authorization|proxy-authorization|cookie|set-cookie)\s*[:=].*$/gi,
      "[redacted header]",
    )
    .replace(
      /\b[\w-]*(?:token|password|secret|credential|api[_-]?key)[\w-]*\s*[:=]\s*(?:"[^"]*"|'[^']*'|[^\s,;]+)/gi,
      "[redacted credential]",
    )
    .slice(0, 512)
    .replace(/\p{Surrogate}$/u, "");
}

function summarizeCause(cause: unknown, depth: number): string {
  if (depth >= 3) return "[truncated cause]";
  if (typeof cause === "string") return redactMessage(cause);
  if (typeof cause !== "object" || cause === null) return errorTag(cause);

  const error = cause as {
    readonly message?: unknown;
    readonly code?: unknown;
    readonly cause?: unknown;
  };
  const code =
    typeof error.code === "string" && /^[A-Z][A-Z0-9_]{0,127}$/.test(error.code)
      ? ` [${error.code}]`
      : "";
  const message = typeof error.message === "string" ? `: ${redactMessage(error.message)}` : "";
  const nested =
    error.cause === undefined ? "" : `; caused by ${summarizeCause(error.cause, depth + 1)}`;
  return `${errorTag(cause)}${code}${message}${nested}`;
}

export function describeUpdateErrorCause(cause: unknown): string {
  try {
    return summarizeCause(cause, 0)
      .slice(0, 1024)
      .replace(/\p{Surrogate}$/u, "");
  } catch {
    return "UnknownError";
  }
}

export function checkFailureMessage(reason: string): string {
  return `Could not check for updates: ${reason}`;
}

export function downloadFailureMessage(cause: unknown): string {
  return cause instanceof UpdaterRequestStalledError
    ? `Download stopped: ${cause.message}.`
    : `Download failed: ${describeUpdateErrorCause(cause)}`;
}

/**
 * electron-updater reports a failed check with this "error" detail. A check that outlived
 * its deadline can fail later, while a download or install that has nothing to do with it runs.
 */
export function isAbandonedCheckFailure(detail: unknown, activeAction: string | undefined) {
  return (
    typeof detail === "string" &&
    detail.startsWith("Cannot check for updates") &&
    activeAction !== undefined &&
    activeAction !== "check"
  );
}
