// Semantic trace for engine-less thread scenarios (start, side chat start, archive, unarchive) from
// v1 stored events in global sequence order (orchestration_v2_events.sequence AUTOINCREMENT,
// 055_OrchestrationV2.ts:20-31). v1 writes thread.created with the whole thread as payload
// (Orchestrator.ts:2448-2453) and thread.archived / thread.unarchived with the updated thread
// (Orchestrator.ts:3538-3541, :3584-3592). Refused commands are placed after every stored event at
// or below the watermark read when the dispatch returned.
//
// A start, archive or unarchive writes only these three events on v1, so any other stored event
// (thread.deleted, a settings or metadata update, ...) is a change the trace cannot express and
// makes it incomplete, as does an archive event that does not archive or an unarchive that does
// not unarchive.
const MAPPED = new Set(["thread.created", "thread.archived", "thread.unarchived"]);

/**
 * A refused v1 command's code. v1 has no stable reason codes: OrchestratorDispatchError carries
 * a message. The two refusals these scenarios observe get their own codes (Orchestrator.ts:2690-2708
 * @ 916b5ccc1b2); any other refusal keeps the error tag.
 */
export function v1RefusalCode(tag: string, message: string): string {
  if (tag === "OrchestratorDispatchError") {
    if (/^Thread \S+ is already archived\.$/.test(message)) return "already_archived";
    if (/^Thread \S+ is not archived\.$/.test(message)) return "not_archived";
  }
  return tag;
}

/** One archive time as a comparable key: DateTime.Utc (decoded) or an ISO string (JSON). */
export function archiveKey(value: unknown): string | null {
  if (value === null || value === undefined) return null;
  if (typeof value === "object" && typeof (value as any).epochMilliseconds === "number") return String((value as any).epochMilliseconds);
  if (typeof value === "string") {
    const ms = Date.parse(value);
    if (Number.isNaN(ms)) throw new Error("unreadable archivedAt " + value);
    return String(ms);
  }
  throw new Error("unreadable archivedAt " + JSON.stringify(value));
}

export function traceFromV1Threads(input: {
  scenario: any;
  stored: readonly any[];
  /** Every scenario thread id, absent ones included (a side chat may name one). */
  threadAliases: ReadonlyMap<string, string>;
  workspace: string;
  refusals: ReadonlyArray<{ watermark: number; event: any }>;
  failure?: string;
}) {
  const { scenario, threadAliases } = input;
  const sorted = [...input.stored].sort((a, b) => a.sequence - b.sequence);
  const alias = (threadId: string) => {
    const a = threadAliases.get(threadId);
    if (a === undefined) throw new Error("event on undeclared thread " + threadId);
    return a;
  };
  let incomplete: string | undefined;
  const semantic: Array<{ sequence: number; event: any }> = [];
  const archivedAt = new Map<string, string | null>();
  const stamps = new Map<string, string>();
  const stamp = (key: string) => {
    if (!stamps.has(key)) stamps.set(key, "a" + (stamps.size + 1));
    return stamps.get(key)!;
  };
  for (const { event, sequence } of sorted) {
    const p = event.payload;
    if (!MAPPED.has(event.type)) {
      incomplete ??= "v1 event " + event.type + " is not mapped by the thread runner";
      continue;
    }
    const thread = alias(event.threadId);
    if (event.type === "thread.created") {
      if (p.lineage?.parentThreadId !== null && p.lineage?.parentThreadId !== undefined) {
        incomplete ??= "a thread with a lineage parent is not mapped (" + event.threadId + ")";
        continue;
      }
      semantic.push({ sequence, event: {
        kind: "thread.created", thread, threadKind: "user",
        ...(p.sideChatOf == null ? {} : { sideChatOf: alias(p.sideChatOf) }),
        model: p.modelSelection.model,
        runtimeMode: p.runtimeMode,
        provider: p.providerInstanceId,
        ...(p.worktreePath == null ? {} : { cwd: p.worktreePath === input.workspace ? "<workspace>" : p.worktreePath }),
      } });
      archivedAt.set(thread, archiveKey(p.archivedAt));
      continue;
    }
    if (!archivedAt.has(thread)) throw new Error(event.type + " before thread.created on " + thread);
    const before = archivedAt.get(thread)!;
    const after = archiveKey(p.archivedAt);
    archivedAt.set(thread, after);
    if (before === after || (event.type === "thread.archived") !== (after !== null)) {
      incomplete ??= event.type + " on " + thread + " moved archivedAt from " + before + " to " + after;
      continue;
    }
    semantic.push({ sequence, event: after === null
      ? { kind: "thread.archived", thread, archived: false }
      : { kind: "thread.archived", thread, archived: true, stamp: stamp(after) } });
  }
  const merged: any[] = [];
  const refusals = [...input.refusals];
  for (const item of semantic) {
    while (refusals.length > 0 && refusals[0]!.watermark < item.sequence) merged.push(refusals.shift()!.event);
    merged.push(item.event);
  }
  for (const r of refusals) merged.push(r.event);
  return {
    v: 1, target: "v1", scenario: scenario.name,
    outcome: input.failure ? { outcome: "error", reason: input.failure } : incomplete ? { outcome: "incomplete", reason: incomplete } : { outcome: "ok" },
    events: merged.map((event, i) => ({ seq: i + 1, ...event })),
    streams: {},
    incomplete: incomplete !== undefined,
  };
}
