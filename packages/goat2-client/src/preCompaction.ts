import type { MachineRef } from "@goat2/contracts-rs";

export const PRE_COMPACTION_CONTEXT_RATIO_THRESHOLD = 0.65;

export function isPreCompactionRecommended(
  usage:
    | {
        readonly usedTokens: number;
        readonly maxTokens?: number | null | undefined;
        readonly lastUsedTokens?: number | null | undefined;
        readonly lastInputTokens?: number | null | undefined;
        readonly autoCompactThreshold?: number | null | undefined;
      }
    | null
    | undefined,
  fallbackMaxTokens?: number | null,
): boolean {
  if (!usage) return false;
  const used =
    typeof usage.lastUsedTokens === "number" && Number.isFinite(usage.lastUsedTokens)
      ? usage.lastUsedTokens
      : typeof usage.lastInputTokens === "number" && Number.isFinite(usage.lastInputTokens)
        ? usage.lastInputTokens
        : usage.usedTokens;
  if (!Number.isFinite(used) || used < 0) return false;
  const max =
    typeof usage.maxTokens === "number" && Number.isFinite(usage.maxTokens) && usage.maxTokens > 0
      ? usage.maxTokens
      : typeof usage.autoCompactThreshold === "number" &&
          Number.isFinite(usage.autoCompactThreshold) &&
          usage.autoCompactThreshold > 0
        ? usage.autoCompactThreshold
        : typeof fallbackMaxTokens === "number" &&
            Number.isFinite(fallbackMaxTokens) &&
            fallbackMaxTokens > 0
          ? fallbackMaxTokens
          : null;
  if (max === null) return false;
  return used / max >= PRE_COMPACTION_CONTEXT_RATIO_THRESHOLD;
}

export function buildPreCompactForkCommand(params: {
  readonly threadId: string;
  readonly title?: string | undefined;
  readonly force?: boolean | undefined;
  readonly machine?: MachineRef | null | undefined;
}) {
  return {
    type: "pre_compact_fork" as const,
    threadId: params.threadId,
    ...(params.title !== undefined ? { title: params.title } : {}),
    ...(params.force ? { force: true } : {}),
    ...(params.machine ? { machine: params.machine } : {}),
  };
}
