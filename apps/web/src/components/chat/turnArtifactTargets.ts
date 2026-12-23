// GOAT 2 (owner 2026-12-08, lane ART-UX): the artifacts a turn created or updated, as chips after its closing answer,
// styled like the launched-thread cards (TurnThreadCards.tsx). A turn's artifact.create / artifact.update /
// artifact.promote calls (direct, or through goat_call) name the artifact by the compact metadata the host keeps on the
// tool row (tool_output.rs read_artifact_ref: artifactId, version, kind, title), by the whole result while it is
// live, or, for an update logged before that, by its own arguments. A create or promote logged before that names no
// artifact until its kept output is read (get_turn_item), as a thread card does. Several writes to one artifact in a
// turn are one chip with the newest version.
import type { OrchestrationV2ProjectedTurnItem, OrchestrationV2TurnItem, RunId } from "@goat2/contracts";
import { goatCallTarget } from "@goat2/contracts/agentSurface/callArguments";
import { resolveGoatMcpShippedToolId } from "@goat2/client/runtime/shared/goatMcpToolPresentation";

import type { TimelineEntry } from "../../session-logic";
import type { MessagesTimelineRow } from "../../timeline/messages-timeline/types";

export type ArtifactCallKind = "create" | "update" | "promote";

/** One artifact a turn wrote: known by id once the row or its kept output names it. */
export interface TurnArtifactTarget {
  /** Stable within the turn: the artifact id, or the source item's id while the id is unknown. */
  readonly key: string;
  readonly artifactId: string | null;
  /** The newest version the turn wrote; null while unknown. */
  readonly version: number | null;
  readonly title: string | null;
  readonly kind: string | null;
  /** "created" when the turn made it (create or promote), else "updated". */
  readonly change: "created" | "updated";
  /** Set while the row names no artifact: the call whose kept output does. */
  readonly result?: OrchestrationV2ProjectedTurnItem;
}

export interface ArtifactCall {
  readonly kind: ArtifactCallKind;
  readonly artifactId: string | null;
  readonly version: number | null;
  readonly title: string | null;
  readonly artifactKind: string | null;
}

const isRecord = (value: unknown): value is Readonly<Record<string, unknown>> =>
  typeof value === "object" && value !== null && !Array.isArray(value);
const text = (value: unknown) => (typeof value === "string" && value.trim().length > 0 ? value : null);
const ARTIFACT_ID = /^art_[A-Za-z0-9]{1,64}$/;
const artifactId = (value: unknown) => (typeof value === "string" && ARTIFACT_ID.test(value) ? value : null);
const versionOf = (value: unknown) =>
  typeof value === "number" && Number.isSafeInteger(value) && value > 0 ? value : null;

const PATH_KIND: Readonly<Record<string, ArtifactCallKind>> = {
  "artifact.create": "create",
  "artifact.update": "update",
  "artifact.promote": "promote",
};
// The host's tool names (catalog artifact.json) as providers spell them: goat_artifact_create,
// mcp__goat__goat_artifact_create, goat.goat_artifact_create, goat-<id>_goat_artifact_create.
const TOOL_NAME = /(?:^|[._:-]|__)goat_artifact_(create|update|promote)$/;

/** The artifact path a call ran and the arguments it ran with, or null for any other tool. */
export function artifactCallTarget(
  toolName: string | null | undefined,
  input: unknown,
): { readonly kind: ArtifactCallKind; readonly args: Readonly<Record<string, unknown>> } | null {
  if (typeof toolName !== "string") return null;
  if (resolveGoatMcpShippedToolId(toolName) === "goat_call") {
    const target = goatCallTarget(input);
    const kind = typeof target.path === "string" ? PATH_KIND[target.path] : undefined;
    return kind === undefined ? null : { kind, args: isRecord(target.args) ? target.args : {} };
  }
  const match = TOOL_NAME.exec(toolName);
  if (!match) return null;
  return { kind: match[1] as ArtifactCallKind, args: isRecord(input) ? input : {} };
}

// A result arrives as the value, an MCP envelope, GOAT's {status, value}, or JSON text inside one.
function resultValue(output: unknown, depth = 0): unknown {
  if (depth > 4) return null;
  if (typeof output === "string") {
    try {
      return resultValue(JSON.parse(output), depth + 1);
    } catch {
      return null;
    }
  }
  if (!isRecord(output)) return null;
  if (isRecord(output.structuredContent)) return resultValue(output.structuredContent, depth + 1);
  if (output.status === "ok" && "value" in output) return resultValue(output.value, depth + 1);
  if (Array.isArray(output.content)) {
    const first: unknown = output.content[0];
    return isRecord(first) ? resultValue(first.text, depth + 1) : null;
  }
  return output;
}

/** The artifact a result (the whole answer, or the compact metadata the row keeps) names. */
export function artifactOfResult(
  output: unknown,
): { readonly artifactId: string; readonly version: number | null; readonly title: string | null; readonly kind: string | null } | null {
  const value = resultValue(output);
  if (!isRecord(value) || !isRecord(value.artifact)) return null;
  const artifact = value.artifact;
  const id = artifactId(artifact.artifactId);
  if (id === null) return null;
  const version =
    (isRecord(value.version) ? versionOf(value.version.version) : null) ??
    versionOf(artifact.version) ??
    versionOf(artifact.latestVersion);
  return { artifactId: id, version, title: text(artifact.title), kind: text(artifact.kind) };
}

/** The artifact write a turn item made, or null when it is another tool, failed, or has not finished. */
export function artifactCallOfItem(item: OrchestrationV2TurnItem): ArtifactCall | null {
  if (item.type !== "dynamic_tool" || item.status !== "completed") return null;
  const target = artifactCallTarget(item.toolName, item.input);
  if (target === null) return null;
  const output: unknown = item.output;
  if (isRecord(output) && output.isError === true) return null;
  const named = artifactOfResult(output);
  if (named !== null) {
    return {
      kind: target.kind,
      artifactId: named.artifactId,
      version: named.version,
      title: named.title ?? text(target.args.title),
      artifactKind: named.kind ?? text(target.args.kind),
    };
  }
  // A row logged before the host kept the artifact: an update still names it by its arguments.
  const expected = versionOf(target.args.expectedVersion);
  const updated = target.kind === "update" ? artifactId(target.args.artifactId) : null;
  return {
    kind: target.kind,
    artifactId: updated,
    version: updated !== null && expected !== null ? expected + 1 : null,
    title: text(target.args.title),
    artifactKind: text(target.args.kind),
  };
}

function merge(existing: TurnArtifactTarget, next: TurnArtifactTarget): TurnArtifactTarget {
  const newer = (next.version ?? 0) >= (existing.version ?? 0) ? next : existing;
  const older = newer === next ? existing : next;
  return {
    key: existing.key,
    artifactId: existing.artifactId ?? next.artifactId,
    version: newer.version ?? older.version,
    title: newer.title ?? older.title,
    kind: newer.kind ?? older.kind,
    change: existing.change === "created" || next.change === "created" ? "created" : "updated",
  };
}

/** The artifacts each run wrote, first write first; one entry per artifact with its newest version. */
export function collectTurnArtifacts(
  timelineEntries: ReadonlyArray<TimelineEntry>,
): ReadonlyMap<RunId, TurnArtifactTarget[]> {
  const byRun = new Map<RunId, TurnArtifactTarget[]>();
  for (const entry of timelineEntries) {
    if (entry.kind !== "work") continue;
    const item = entry.entry.structuredPayload;
    const runId = entry.entry.runId as RunId | null | undefined;
    if (item === undefined || runId == null) continue;
    const call = artifactCallOfItem(item);
    if (call === null) continue;
    const projected = entry.entry.projectedItem;
    const next: TurnArtifactTarget = {
      key: call.artifactId ?? "item:" + entry.entry.id,
      artifactId: call.artifactId,
      version: call.version,
      title: call.title,
      kind: call.artifactKind,
      change: call.kind === "update" ? "updated" : "created",
      ...(call.artifactId === null && projected !== undefined ? { result: projected } : {}),
    };
    const targets = byRun.get(runId) ?? [];
    const index = next.artifactId === null ? -1 : targets.findIndex((t) => t.artifactId === next.artifactId);
    if (index === -1) targets.push(next);
    else targets[index] = merge(targets[index] as TurnArtifactTarget, next);
    byRun.set(runId, targets);
  }
  return byRun;
}

export function turnArtifactTargetsEqual(
  left: ReadonlyArray<TurnArtifactTarget>,
  right: ReadonlyArray<TurnArtifactTarget>,
): boolean {
  return (
    left.length === right.length &&
    left.every((target, index) => {
      const other = right[index];
      return (
        other !== undefined &&
        target.key === other.key &&
        target.artifactId === other.artifactId &&
        target.version === other.version &&
        target.title === other.title &&
        target.kind === other.kind &&
        target.change === other.change &&
        target.result?.sourceItemId === other.result?.sourceItemId
      );
    })
  );
}

/**
 * Puts the artifacts each run wrote in one chip row after its closing answer, after the run's thread cards when it
 * has both.
 */
export function attachTurnArtifactCards(
  rows: MessagesTimelineRow[],
  timelineEntries: ReadonlyArray<TimelineEntry>,
): MessagesTimelineRow[] {
  const byRun = collectTurnArtifacts(timelineEntries);
  if (byRun.size === 0) return rows;
  const out: MessagesTimelineRow[] = [];
  for (let index = 0; index < rows.length; index += 1) {
    const row = rows[index] as MessagesTimelineRow;
    out.push(row);
    if (row.kind !== "message" || !row.showAssistantMeta || !row.message.runId) continue;
    const runId = row.message.runId;
    const targets = byRun.get(runId);
    if (targets === undefined || targets.length === 0) continue;
    const following = rows[index + 1];
    if (following?.kind === "thread-cards" && following.runId === runId) {
      out.push(following);
      index += 1;
    }
    out.push({ kind: "artifact-cards", id: "artifact-cards:" + row.message.id, createdAt: row.createdAt, runId, targets });
  }
  return out;
}
