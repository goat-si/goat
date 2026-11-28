// Account quota state in Codex account/rateLimits/updated frames is account data. A recorded
// frame keeps its shape: only the limit id and window lengths survive; usage, reset times,
// credits, plan and spend fields become neutral. Allowlist: anything not named here is dropped.
export function neutralRateLimits(limits: any): any {
  const window = (w: any) =>
    w === null || w === undefined
      ? null
      : { usedPercent: 0, windowDurationMins: typeof w.windowDurationMins === "number" ? w.windowDurationMins : null, resetsAt: null };
  return {
    limitId: typeof limits?.limitId === "string" ? limits.limitId : null,
    limitName: null,
    normalModelSlug: null,
    primary: window(limits?.primary),
    secondary: window(limits?.secondary),
    credits: limits?.credits === null || limits?.credits === undefined ? null : { hasCredits: false, unlimited: false, balance: null },
    individualLimit: null,
    spendControlReached: null,
    planType: null,
    rateLimitReachedType: null,
  };
}

// Applies neutralRateLimits to every account/rateLimits/updated frame of recorded records.
export function scrubAccountState<T extends { frame?: any }>(records: T[]): T[] {
  return records.map((record) =>
    record.frame?.method === "account/rateLimits/updated" && record.frame.params?.rateLimits !== undefined
      ? { ...record, frame: { ...record.frame, params: { ...record.frame.params, rateLimits: neutralRateLimits(record.frame.params.rateLimits) } } }
      : record,
  );
}
