import { resolveGoatMcpItemCall, resolveGoatMcpShippedToolId } from "./goatMcpToolPresentationBase.ts";

// The threads a turn started or messaged, read from its thread_created items and its GOAT tool calls, as one card per
// thread after the turn's answer. Mobile reads it (apps/mobile TurnThreadCards); the web keeps its own lifted copy
// (apps/web/src/v1/components/chat/turnThreadTargets.ts, goatThreadCalls.ts) with the same rules.

/** A turn item, as much of it as a thread call or a thread_created item needs. */
export interface TurnThreadItem {
  readonly type: string;
  readonly status?: string;
  readonly toolName?: string | null;
  readonly input?: unknown;
  readonly output?: unknown;
  readonly outputOmitted?: boolean;
  readonly targetThreadId?: string;
  readonly title?: string | null;
}

/** A goat tool call that started or messaged other threads, read from its arguments and result. */
export interface GoatThreadCall {
  readonly kind: "launch" | "create_many" | "ssh_launch" | "task" | "send";
  /** The threads the call reached, in result order. */
  readonly threadIds: readonly string[];
  /** thread.send: the message it delivered. */
  readonly messageId: string | null;
  /** The other machine the call reached by its label; a local launch's result names this machine, so no host. */
  readonly host: string | null;
  /** The peer's node id when the call ran on another machine over Pen 2 (the result's peerNodeId). */
  readonly nodeId: string | null;
  readonly title: string | null;
  /**
   * Whether the result read is the whole result, so host and nodeId say where the threads are. The host keeps a tool's
   * output out of the log (thread-store blob.rs prepare_item, outputOmitted) and clients get only its compact metadata
   * (thread ids, never host or peerNodeId): such a call names no machine until its kept output is read (get_turn_item).
   */
  readonly placed: boolean;
}

const KIND_BY_TOOL: Readonly<Record<string, GoatThreadCall["kind"]>> = {
  goat_thread_launch: "launch",
  create_threads: "create_many",
  goat_ssh_thread_launch: "ssh_launch",
  // task.create: a remote one starts its thread on the other machine and its result names it like a launch's.
  delegate_task: "task",
  goat_thread_send: "send",
};

const isRecord = (value: unknown): value is Readonly<Record<string, unknown>> =>
  typeof value === "object" && value !== null && !Array.isArray(value);

const text = (value: unknown) => (typeof value === "string" && value.length > 0 ? value : null);

// Tool results arrive as the value itself, an MCP envelope, or JSON text inside one.
function resultValue(output: unknown, depth = 0): unknown {
  if (depth > 4) return null;
  if (typeof output === "string") {
    try {
      return resultValue(JSON.parse(output), depth + 1);
    } catch {
      return null;
    }
  }
  if (!isRecord(output)) return output;
  if (isRecord(output.structuredContent)) return resultValue(output.structuredContent, depth + 1);
  if (output.status === "ok" && "value" in output) return resultValue(output.value, depth + 1);
  if (Array.isArray(output.content)) {
    const first: unknown = output.content[0];
    return isRecord(first) ? resultValue(first.text, depth + 1) : null;
  }
  return output;
}

/** The thread call a turn item made, or null when it is another tool or has no result yet. */
export function readGoatThreadCall(item: TurnThreadItem): GoatThreadCall | null {
  if (item.type !== "dynamic_tool" || item.status !== "completed") return null;
  const call = resolveGoatMcpItemCall({ toolName: item.toolName, input: item.input });
  const id = resolveGoatMcpShippedToolId(call.toolName);
  const kind = id === null ? null : (KIND_BY_TOOL[id] ?? null);
  if (kind === null) return null;
  const args = isRecord(call.input) ? call.input : {};
  const result = resultValue(item.output);
  const records = isRecord(result)
    ? Array.isArray(result.threads)
      ? result.threads.filter(isRecord)
      : [result]
    : [];
  const threadIds = records.flatMap((record) => {
    const threadId =
      text(record.threadId) ?? (isRecord(record.thread) ? text(record.thread.threadId) : null);
    return threadId === null ? [] : [threadId];
  });
  if (threadIds.length === 0) return null;
  const first = records[0] ?? {};
  const nodeId = text(first.peerNodeId);
  return {
    kind,
    threadIds,
    messageId: kind === "send" ? text(first.messageId) : null,
    host: kind === "send" || nodeId !== null ? text(first.host) : null,
    nodeId,
    title: text(args.title) ?? text(first.title),
    placed: item.outputOmitted !== true,
  };
}

/** A thread a turn started or messaged, shown as a card at the end of that turn. */
export interface TurnThreadTarget<Ref> {
  readonly threadId: string;
  readonly title: string | null;
  readonly via: "launch" | "send";
  /** The machine the thread runs on when it is not the timeline's own: the label the call named it by... */
  readonly host: string | null;
  /** ...and its node id when the result names the peer (a launch or send over Pen 2). */
  readonly nodeId: string | null;
  /**
   * Set while nothing the timeline holds says which machine the thread runs on: the call that started or messaged it,
   * whose kept output does (keptResultPlace). A thread_created item names no machine, a remote launch's included.
   */
  readonly result?: Ref;
}

/** One turn item in timeline order, with its run and the caller's handle for reading its kept output. */
export interface TurnThreadEntry<Ref> {
  readonly runId: string | null;
  readonly item: TurnThreadItem;
  readonly ref: Ref;
}

interface DraftTarget<Ref> {
  target: TurnThreadTarget<Ref>;
  /** Whether host and nodeId are known (a whole tool result named them) or only "no machine named yet". */
  placed: boolean;
}

// Two mentions of one thread id are one card unless both name machines and the machines differ. An unplaced mention
// joins a launch that places it or a mention on this machine; a send to another machine stays its own card.
function sameThread<Ref>(existing: DraftTarget<Ref>, next: DraftTarget<Ref>): boolean {
  if (existing.target.threadId !== next.target.threadId) return false;
  if (existing.placed && next.placed) {
    return existing.target.host === next.target.host && existing.target.nodeId === next.target.nodeId;
  }
  if (!existing.placed && !next.placed) return true;
  const placed = existing.placed ? existing.target : next.target;
  return placed.via === "launch" || (placed.host === null && placed.nodeId === null);
}

function mergeThread<Ref>(existing: DraftTarget<Ref>, next: DraftTarget<Ref>): DraftTarget<Ref> {
  const placedBy = existing.placed ? existing : next.placed ? next : null;
  const result = placedBy === null ? (existing.target.result ?? next.target.result) : undefined;
  return {
    placed: placedBy !== null,
    target: {
      threadId: existing.target.threadId,
      title: existing.target.title ?? next.target.title,
      // A launch outranks a send to the same thread, whichever came first.
      via: existing.target.via === "launch" || next.target.via === "launch" ? "launch" : "send",
      host: (placedBy ?? existing).target.host,
      nodeId: (placedBy ?? existing).target.nodeId,
      ...(result !== undefined ? { result } : {}),
    },
  };
}

/** Threads each run started (thread_created items, launch calls) or messaged, first mention first. */
export function collectTurnThreadTargets<Ref>(
  entries: Iterable<TurnThreadEntry<Ref>>,
): ReadonlyMap<string, ReadonlyArray<TurnThreadTarget<Ref>>> {
  const byRun = new Map<string, DraftTarget<Ref>[]>();
  const add = (runId: string | null, next: DraftTarget<Ref>) => {
    if (runId === null) return;
    const drafts = byRun.get(runId) ?? [];
    const index = drafts.findIndex((existing) => sameThread(existing, next));
    const existing = index === -1 ? undefined : drafts[index];
    if (existing === undefined) drafts.push(next);
    else drafts[index] = mergeThread(existing, next);
    byRun.set(runId, drafts);
  };
  for (const { runId, item, ref } of entries) {
    if (item.type === "thread_created") {
      const threadId = text(item.targetThreadId);
      if (threadId !== null) {
        add(runId, {
          placed: false,
          target: { threadId, title: text(item.title), via: "launch", host: null, nodeId: null },
        });
      }
      continue;
    }
    const call = readGoatThreadCall(item);
    if (call === null) continue;
    for (const threadId of call.threadIds) {
      add(runId, {
        placed: call.placed,
        target: {
          threadId,
          title: call.kind === "send" || call.threadIds.length > 1 ? null : call.title,
          via: call.kind === "send" ? "send" : "launch",
          host: call.host,
          nodeId: call.nodeId,
          ...(call.placed ? {} : { result: ref }),
        },
      });
    }
  }
  return new Map([...byRun].map(([runId, drafts]) => [runId, drafts.map((draft) => draft.target)]));
}

/** Where a thread runs, as a turn's call named it: no host for the timeline's own machine. */
export interface TurnThreadPlace {
  readonly threadId: string;
  readonly host: string | null;
  readonly nodeId: string | null;
}

/**
 * Where the kept output of the call that started or messaged a thread says it runs: null until that output is read,
 * or when it names no such thread.
 */
export function keptResultPlace(
  threadId: string,
  kept: TurnThreadItem | null | undefined,
): TurnThreadPlace | null {
  if (kept == null) return null;
  const call = readGoatThreadCall(kept);
  if (call === null || !call.placed || !call.threadIds.includes(threadId)) return null;
  return { threadId, host: call.host, nodeId: call.nodeId };
}

export function turnThreadTargetsEqual<Ref>(
  left: ReadonlyArray<TurnThreadTarget<Ref>>,
  right: ReadonlyArray<TurnThreadTarget<Ref>>,
): boolean {
  return (
    left.length === right.length &&
    left.every((target, index) => {
      const other = right[index];
      return (
        other !== undefined &&
        target.threadId === other.threadId &&
        target.title === other.title &&
        target.via === other.via &&
        target.host === other.host &&
        target.nodeId === other.nodeId &&
        target.result === other.result
      );
    })
  );
}
