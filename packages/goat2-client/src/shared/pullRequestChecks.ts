/** The parts of a pull request detail the checks merge reads and replaces. */
interface ChecksSubject {
  readonly observedAt?: number | undefined;
  readonly state: string;
  readonly checks: ReadonlyArray<unknown>;
}

export function resolvePullRequestDetailChecks<Detail extends ChecksSubject>(
  detail: Detail | null,
  checks: {
    readonly observedAt?: number | undefined;
    readonly state: Detail["state"];
    readonly checks: Detail["checks"];
  } | null,
  checksAreNewer: boolean,
): Detail | null {
  if (detail === null || checks === null) return detail;
  const newer =
    detail.observedAt !== undefined && checks.observedAt !== undefined
      ? checks.observedAt >= detail.observedAt
      : checksAreNewer;
  return newer
    ? {
        ...detail,
        state: detail.state === "merged" ? "merged" : checks.state,
        checks: checks.checks,
      }
    : detail;
}

/** Checks still running are worth a tighter poll than a settled head. */
export function pullRequestChecksRefreshIntervalMs(
  checks: ReadonlyArray<{ readonly status: string }>,
): number {
  return checks.length === 0 ||
    checks.some((check) => check.status === "pending" || check.status === "action-required")
    ? 45_000
    : 60_000;
}
