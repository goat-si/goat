/** A provider failure can wrap the permission error in a domain error or transport cause. */
export function queryFailureMatches(error: unknown, codes: readonly string[]): boolean {
  const seen = new Set<unknown>();
  while (error && typeof error === "object" && !seen.has(error)) {
    seen.add(error);
    const failure = error as { _tag?: unknown; code?: unknown; reason?: unknown; cause?: unknown };
    if (
      [failure._tag, failure.code, failure.reason].some(
        (v) => typeof v === "string" && codes.includes(v),
      )
    )
      return true;
    error = failure.cause ?? (error as { error?: unknown }).error;
  }
  return false;
}

export function queryDenied(error: unknown): boolean {
  return queryFailureMatches(error, [
    "EnvironmentAuthorizationError",
    "permission",
    "authentication",
    "access_denied",
    "forbidden",
    "unauthorized",
    "unauthenticated",
    "authentication_required",
    "cli_unauthenticated",
    "cli-unauthenticated",
    "permission_denied",
    "not_authorized",
  ]);
}
