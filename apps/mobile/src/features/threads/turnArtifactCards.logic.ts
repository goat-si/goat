import type { OrchestrationV2ProjectedTurnItem, OrchestrationV2TurnItem } from "@goat2/contracts";
import { goatCallTarget } from "@goat2/contracts/agentSurface/callArguments";
import { resolveGoatMcpShippedToolId } from "@goat2/shared/goatMcpToolPresentation";
import type { ThreadFeedEntry } from "../../lib/threadActivity";

export interface Target {
  readonly key: string;
  readonly artifactId: string | null;
  readonly title: string | null;
  readonly version: number | null;
  readonly result?: OrchestrationV2ProjectedTurnItem;
}

const record = (value: unknown): value is Record<string, unknown> => typeof value === "object" && value !== null && !Array.isArray(value);
const idOf = (value: unknown) => typeof value === "string" && /^art_[A-Za-z0-9]{1,64}$/u.test(value) ? value : null;
const numberOf = (value: unknown) => typeof value === "number" && Number.isSafeInteger(value) && value > 0 ? value : null;
function resultValue(value: unknown, depth = 0): unknown {
  if (depth > 4) return null;
  if (typeof value === "string") { try { return resultValue(JSON.parse(value), depth + 1); } catch { return null; } }
  if (!record(value) || value.isError === true) return null;
  if (record(value.structuredContent)) return resultValue(value.structuredContent, depth + 1);
  if (value.status === "ok" && "value" in value) return resultValue(value.value, depth + 1);
  if (Array.isArray(value.content)) return record(value.content[0]) ? resultValue(value.content[0].text, depth + 1) : null;
  return value;
}
export function artifactResult(value: unknown): { artifactId: string; title: string | null; version: number | null } | null {
  const result = resultValue(value);
  if (!record(result) || !record(result.artifact)) return null;
  const artifactId = idOf(result.artifact.artifactId);
  if (artifactId === null) return null;
  return { artifactId, title: typeof result.artifact.title === "string" ? result.artifact.title : null,
    version: (record(result.version) ? numberOf(result.version.version) : null) ?? numberOf(result.artifact.version) ?? numberOf(result.artifact.latestVersion) };
}
function targetOf(item: OrchestrationV2TurnItem, projected: OrchestrationV2ProjectedTurnItem): Target | null {
  if (item.type !== "dynamic_tool" || item.status !== "completed" || item.toolName === null) return null;
  let kind: string | null = null;
  let args: Record<string, unknown> = record(item.input) ? item.input : {};
  if (resolveGoatMcpShippedToolId(item.toolName) === "goat_call") {
    const call = goatCallTarget(item.input);
    if (typeof call.path === "string" && ["artifact.create", "artifact.update", "artifact.promote"].includes(call.path)) kind = call.path.slice(9);
    args = record(call.args) ? call.args : {};
  } else kind = /(?:^|[._:-]|__)goat_artifact_(create|update|promote)$/u.exec(item.toolName)?.[1] ?? null;
  if (kind === null || (record(item.output) && item.output.isError === true)) return null;
  const found = artifactResult(item.output);
  const artifactId = found?.artifactId ?? (kind === "update" ? idOf(args.artifactId) : null);
  const expected = numberOf(args.expectedVersion);
  return { key: artifactId ?? "item:" + projected.sourceItemId, artifactId,
    title: found?.title ?? (typeof args.title === "string" ? args.title : null),
    version: found?.version ?? (artifactId && expected !== null ? expected + 1 : null),
    ...(artifactId === null ? { result: projected } : {}) };
}

export function collectFeedTurnArtifacts(feed: ReadonlyArray<ThreadFeedEntry>): ReadonlyMap<string, readonly Target[]> {
  const byRun = new Map<string, Target[]>();
  for (const entry of feed) {
    if (entry.type !== "activity-group") continue;
    for (const activity of entry.activities) {
      const run = activity.projectedItem.item.runId ?? activity.runId;
      if (run === null) continue;
      const target = targetOf(activity.projectedItem.item, activity.projectedItem);
      if (target === null) continue;
      const list = byRun.get(run) ?? [];
      const index = target.artifactId === null ? -1 : list.findIndex((old) => old.artifactId === target.artifactId);
      if (index < 0) list.push(target);
      else if ((target.version ?? 0) >= (list[index]!.version ?? 0)) list[index] = { ...target, title: target.title ?? list[index]!.title };
      byRun.set(run, list);
    }
  }
  return byRun;
}

export function createTurnArtifactsCache() {
  let lastFeed: ReadonlyArray<ThreadFeedEntry> | null = null;
  let previous: ReadonlyMap<string, readonly Target[]> = new Map();
  return (feed: ReadonlyArray<ThreadFeedEntry>) => {
    if (feed === lastFeed) return previous;
    lastFeed = feed;
    const next = collectFeedTurnArtifacts(feed);
    const equal = previous.size === next.size && [...previous].every(([run, targets]) => {
      const other = next.get(run);
      return other !== undefined && targets.length === other.length && targets.every((target, index) => {
        const candidate = other[index];
        return candidate !== undefined && target.key === candidate.key && target.artifactId === candidate.artifactId && target.title === candidate.title && target.version === candidate.version && target.result === candidate.result;
      });
    });
    if (!equal) previous = next;
    return previous;
  };
}

