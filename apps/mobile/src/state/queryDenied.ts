/** Effect failures can still expose a previous success. Access loss always takes precedence. */
export function queryDenied(error: unknown): boolean {
  if (!error || typeof error !== "object") return false;
  const { _tag, code, reason } = error as { _tag?: string; code?: string; reason?: string };
  return (
    _tag === "EnvironmentAuthorizationError" ||
    [code, reason].some(
      (value) =>
        value &&
        [
          "permission",
          "authentication",
          "access_denied",
          "forbidden",
          "unauthorized",
          "permission_denied",
        ].includes(value),
    )
  );
}
