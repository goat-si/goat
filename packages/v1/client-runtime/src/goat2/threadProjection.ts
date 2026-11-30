import {
  OrchestrationV2AppThread, OrchestrationV2ConversationMessage, OrchestrationV2DomainEvent,
  OrchestrationV2ExecutionNode, OrchestrationV2Run, OrchestrationV2RuntimeRequest,
  OrchestrationV2TurnItem,
} from "@goat/contracts";
import type { OrchestrationV2ThreadProjection } from "@goat/contracts";
import type { LogLine, ThreadCard, TurnItem, QueuedInput, RequestOpened } from "@goat2/contracts-rs";
import * as Schema from "effect/Schema";
import * as DateTime from "effect/DateTime";
import { createOrchestrationV2TurnItemVisibility } from "@goat/shared/orchestrationV2Timeline";

type Thread = typeof OrchestrationV2AppThread.Type;
type Run = typeof OrchestrationV2Run.Type;
type Node = typeof OrchestrationV2ExecutionNode.Type;
type Message = typeof OrchestrationV2ConversationMessage.Type;
type Item = typeof OrchestrationV2TurnItem.Type;
type Request = typeof OrchestrationV2RuntimeRequest.Type;
type Event = typeof OrchestrationV2DomainEvent.Type;
const decodeThread = Schema.decodeUnknownSync(OrchestrationV2AppThread);
const decodeRun = Schema.decodeUnknownSync(OrchestrationV2Run);
const decodeNode = Schema.decodeUnknownSync(OrchestrationV2ExecutionNode);
const decodeMessage = Schema.decodeUnknownSync(OrchestrationV2ConversationMessage);
const decodeItem = Schema.decodeUnknownSync(OrchestrationV2TurnItem);
const decodeRequest = Schema.decodeUnknownSync(OrchestrationV2RuntimeRequest);
const decodeEvent = Schema.decodeUnknownSync(OrchestrationV2DomainEvent);
const date = (s: string) => DateTime.makeUnsafe(s);
const iso = (d: DateTime.Utc | null | undefined) => d ? DateTime.formatIso(d) : null;
const nodeId = (runId: string) => `goat2-run-node:${runId}`;
const threadNodeId = (id: string) => `goat2-thread-node:${id}`;
const queueRunId = (id: string) => `goat2-queued-input:${id}`;

type Input = QueuedInput & { at: string; starting: boolean };
/** Mutable accumulator; callers must consume lines in sequence and retain the returned state. */
export interface ThreadFoldState {
  readonly threadId: string;
  thread: Thread | null;
  card: ThreadCard | undefined;
  updatedAt: string | null;
  runs: Map<string, Run>;
  nodes: Map<string, Node>;
  messages: Map<string, Message>;
  items: Map<string, Item>;
  requests: Map<string, Request>;
  inputs: Map<string, Input>;
  pendingSteers: Map<string, Input>;
  steered: Map<string, Input>;
  held: Map<string, Map<string, Input>>;
  activeRunId: string | null;
  activeInputs: string[];
  runningChildren: Set<string>;
  counters: { inputs: number; runs: number; items: number };
  reachedEngine: boolean;
  ordinal: number;
  lastEvents: Event[];
  snapshotRequired: boolean;
}

function initial(threadId: string, card?: ThreadCard): ThreadFoldState {
  return { threadId, card, thread: card ? threadFrom(card, threadId, card.updatedAt) : null,
    updatedAt: card?.updatedAt ?? null, runs: new Map(), nodes: new Map(), messages: new Map(),
    items: new Map(), requests: new Map(), inputs: new Map(), pendingSteers: new Map(), steered: new Map(), held: new Map(),
    activeRunId: null, activeInputs: [], runningChildren: new Set(), counters: { inputs: 0, runs: 0, items: 0 }, reachedEngine: false, ordinal: 0, lastEvents: [], snapshotRequired: false };
}
function threadFrom(source: Pick<ThreadCard, "title" | "projectId" | "engine" | "parent"> & Partial<ThreadCard>, threadId: string, at: string): Thread {
  const parent = source.parent?.threadId ?? source.forkedFrom?.threadId ?? null;
  return decodeThread({ id: threadId, projectId: source.projectId ?? `goat2-folder:${source.engine.cwd}`,
    title: source.title, providerInstanceId: source.engine.providerInstanceId,
    modelSelection: { ...source.engine.modelSelection, options: source.engine.modelSelection.options ?? undefined },
    runtimeMode: source.engine.runtimeMode, interactionMode: "default", branch: source.workspace?.branch ?? null,
    worktreePath: source.workspace?.worktreePath ?? null, activeProviderThreadId: null,
    lineage: { parentThreadId: parent, relationshipToParent: source.parent ? "subagent" : source.forkedFrom ? "fork" : null, rootThreadId: parent ?? threadId },
    latestAnswerExcerpt: (source.latestAnswerExcerpt ?? "").slice(0, 160), sideChatOf: source.sideChatOf ?? null,
    forkedFrom: source.forkedFrom?.runId ? { type: "run", threadId: source.forkedFrom.threadId, runId: source.forkedFrom.runId } : null,
    createdBy: "user", creationSource: "web", createdAt: date(at), updatedAt: date(source.updatedAt ?? at),
    archivedAt: source.archivedAt ? date(source.archivedAt) : null, settledOverride: source.settledOverride ?? null, settledAt: source.settledAt ? date(source.settledAt) : null,
    unsettledAt: source.unsettledAt ? date(source.unsettledAt) : null, snoozedUntil: source.snoozedUntil ? date(source.snoozedUntil) : null, snoozedAt: source.snoozedAt ? date(source.snoozedAt) : null,
    pinnedAt: source.pinnedAt ? date(source.pinnedAt) : null, pinOrderKey: source.pinOrderKey ?? null, lastVisitedAt: null, deletedAt: null });
}
function event(state: ThreadFoldState, line: LogLine, type: string, payload: unknown) {
  state.lastEvents.push(decodeEvent({ id: `goat2:${line.seq}:${state.lastEvents.length}`, threadId: state.threadId,
    occurredAt: date(line.at), type, payload }));
}
function putRun(s: ThreadFoldState, l: LogLine, run: Run) {
  const exists = s.runs.has(run.id); s.runs.set(run.id, run); event(s, l, exists ? "run.updated" : "run.created", run);
}
function putNode(s: ThreadFoldState, l: LogLine, runId: string | null, status: string, startedAt: string | null, completedAt: string | null) {
  // These nodes represent a GOAT 2 run, not a provider execution tree. All provider references
  // are unknown; nulls and root_turn/system are the least-claiming v1-required fields.
  const id = runId ? nodeId(runId) : threadNodeId(s.threadId);
  const n = decodeNode({ id, threadId: s.threadId, runId, parentNodeId: null, rootNodeId: id,
    kind: runId ? "root_turn" : "system", status, countsForRun: runId !== null,
    providerThreadId: null, providerTurnId: null, nativeItemRef: null, runtimeRequestId: null,
    checkpointScopeId: null, startedAt: startedAt ? date(startedAt) : null, completedAt: completedAt ? date(completedAt) : null });
  s.nodes.set(id, n); event(s, l, "node.updated", n); return id;
}
function putMessage(s: ThreadFoldState, l: LogLine, raw: unknown) {
  const m = decodeMessage(raw); s.messages.set(m.id, m); event(s, l, "message.updated", m);
}
function inputMessage(s: ThreadFoldState, l: LogLine, input: Input, runId: string | null) {
  const from = input.source.kind;
  putMessage(s, l, { id: input.inputId, threadId: s.threadId, runId, nodeId: runId ? nodeId(runId) : null,
    role: "user", createdBy: from === "user" ? "user" : from === "child" ? "agent" : "system",
    creationSource: from === "user" ? "mobile" : "server", ...(from === "child" ? { senderThreadId: input.source.threadId } : {}),
    text: input.text, attachments: input.attachments ?? [], streaming: false, createdAt: date(input.at), updatedAt: date(l.at) });
}
function runFor(s: ThreadFoldState, id: string, messageId: string, at: string, status: string, ordinal: number): Run {
  if (!s.thread) throw new Error("thread.created or card is required before runs");
  return decodeRun({ id, threadId: s.threadId, ordinal, providerInstanceId: s.thread.providerInstanceId,
    modelSelection: s.thread.modelSelection, providerThreadId: null, userMessageId: messageId,
    rootNodeId: nodeId(id), activeAttemptId: null, status, requestedAt: date(at),
    startedAt: status === "queued" || status === "starting" ? null : date(at), completedAt: null, checkpointId: null, contextHandoffId: null });
}
function queueInput(s: ThreadFoldState, l: LogLine, q: Input) {
  s.inputs.set(q.inputId, q); inputMessage(s, l, q, null);
  const id = queueRunId(q.inputId); const previous = s.runs.get(id);
  const status = q.starting ? "starting" as const : "queued" as const;
  const run = previous ? { ...previous, status, queueHeld: false } : runFor(s, id, q.inputId, q.at, status, ++s.ordinal);
  putNode(s, l, id, "pending", null, null); putRun(s, l, run);
}
function leaveQueue(s: ThreadFoldState, l: LogLine, id: string, status: "completed" | "cancelled" = "cancelled") {
  s.inputs.delete(id);
  const run = s.runs.get(queueRunId(id));
  if (run && (run.status === "queued" || run.status === "starting")) {
    putRun(s, l, { ...run, status, completedAt: date(l.at) });
    putNode(s, l, run.id, status, null, l.at);
  }
}
function holdInput(s: ThreadFoldState, l: LogLine, key: string, q: Input) {
  // v1 has no resend-hold entity; a queued run with queueHeld retains the words
  // and prevents an automatic start until the GOAT 2 resend decision arrives.
  const held = new Map(s.held.get(key) ?? []); held.set(q.inputId, q); s.held.set(key, held);
  queueInput(s, l, { ...q, starting: false }); s.inputs.delete(q.inputId);
  const run = s.runs.get(queueRunId(q.inputId)); if (run) putRun(s, l, { ...run, queueHeld: true });
  if (!s.requests.has(key)) putRequest(s, l, { requestId: key, runId: key.slice("resend:".length), itemId: null, kind: "resend", summary: "The input may not have reached the engine. Resend or drop it." } as RequestOpened);
}
function asItem(raw: TurnItem, runId: string): Item {
  // Item IDs can be reused across runs (apps/web/src/host/store.ts:368); namespace the v1 ID.
  const itemId = (id: string) => `goat2-item:${runId}:${id}`;
  const src = raw as unknown as Record<string, unknown>;
  const common = { ...src, id: itemId(raw.id), parentItemId: raw.parentItemId ? itemId(raw.parentItemId) : null,
    nodeId: raw.runId ? nodeId(raw.runId) : null, nativeItemRef: raw.nativeItemRef,
    startedAt: raw.startedAt ? date(raw.startedAt) : null, completedAt: raw.completedAt ? date(raw.completedAt) : null, updatedAt: date(raw.updatedAt) };
  try { return decodeItem(common); } catch {
    // v1 has no renderer for GOAT 2 screen_cell, workspace_preparation or future/incompatible bodies.
    return decodeItem({ ...common, type: "system_notice", message: `This ${String(src.type)} item is not shown on this version.`, severity: "info" });
  }
}
function putItem(s: ThreadFoldState, l: LogLine, item: Item) { s.items.set(item.id, item); event(s, l, "turn-item.updated", item); }
function requestKind(kind: string): string | null {
  switch (kind) { case "approval": return "permission"; case "question": case "resend": return "user_input"; case "signin": return "auth_refresh"; default: return null; }
}
function putRequest(s: ThreadFoldState, l: LogLine, raw: RequestOpened) {
  const kind = requestKind(raw.kind);
  if (!kind) {
    // These request protocols have no equivalent actionable v1 runtime request.
    // Keep the request visible instead of pretending it was answered.
    const id = `goat2-request-notice:${raw.requestId}`;
    const notice = decodeItem({ id, threadId: s.threadId, runId: raw.runId, nodeId: raw.runId ? nodeId(raw.runId) : null,
      providerThreadId: null, providerTurnId: null, nativeItemRef: null, parentItemId: null, ordinal: l.seq,
      status: "waiting", title: null, startedAt: date(l.at), completedAt: null, updatedAt: date(l.at),
      type: "system_notice", message: `Request (${raw.kind}): ${raw.summary}. This request is not supported on this version.`, severity: "warning" });
    putItem(s, l, notice); s.snapshotRequired = true; return;
  }
  const n = raw.runId ? nodeId(raw.runId) : threadNodeId(s.threadId);
  if (!s.nodes.has(n)) putNode(s, l, raw.runId, "waiting", null, null);
  const inline = raw.item ? asItem(raw.item, raw.runId ?? `thread:${s.threadId}`) : null;
  const actualKind = inline?.type === "approval_request" ? inline.requestKind : kind;
  const request = decodeRequest({ id: raw.requestId, nodeId: n, providerTurnId: null, nativeRequestRef: null, kind: actualKind,
    // The synthetic session satisfies v1’s live gate; answers use resolve_request.
    status: "pending", responseCapability: { type: "live", providerSessionId: `goat2-session:${s.threadId}` },
    createdAt: date(raw.openedAt ?? l.at), resolvedAt: null });
  s.requests.set(request.id, request); event(s, l, "runtime-request.updated", request);
  if (raw.kind === "resend") {
    const id = `goat2-resend-question:${raw.requestId}`;
    putItem(s, l, decodeItem({ id, threadId: s.threadId, runId: raw.runId, nodeId: n, providerThreadId: null, providerTurnId: null, nativeItemRef: null, parentItemId: null, ordinal: l.seq, status: "waiting", title: null, startedAt: date(raw.openedAt ?? l.at), completedAt: null, updatedAt: date(l.at), type: "user_input_request", requestId: raw.requestId, questions: [{ id: "goat2-resend", header: "Delivery unknown", question: raw.summary, options: [{ label: "Resend", description: "Send this input again." }, { label: "Drop", description: "Discard this input." }], allowCustomAnswer: false, required: true }] }));
  }
  if (inline) putItem(s, l, inline);
}

/** Applies a line in place. Checkpoints replace only fold-owned data, preserving loaded
 * transcript history, as in apps/web/src/host/store.ts:611-710. */
export function applyLine(s: ThreadFoldState, l: LogLine): ThreadFoldState {
  s.lastEvents = []; s.snapshotRequired = false;
  if (l.v > 2) { s.snapshotRequired = true; return s; }
  switch (l.type) {
    case "thread.created":
      s.thread = threadFrom(s.card ? { ...s.card, ...l } : l, s.threadId, l.at); event(s, l, "thread.created", s.thread); break;
    case "thread.changed": {
      if (!s.thread) throw new Error("thread.changed before thread.created or card");
      const t = s.thread;
      s.thread = { ...t, title: (l.title ?? t.title) as Thread["title"],
        providerInstanceId: (l.providerInstanceId ?? t.providerInstanceId) as Thread["providerInstanceId"],
        modelSelection: (l.modelSelection ?? t.modelSelection) as Thread["modelSelection"],
        runtimeMode: (l.runtimeMode ?? t.runtimeMode) as Thread["runtimeMode"],
        branch: (l.workspace === undefined ? t.branch : l.workspace?.branch ?? null) as Thread["branch"],
        worktreePath: (l.workspace === undefined ? t.worktreePath : l.workspace?.worktreePath ?? null) as Thread["worktreePath"],
        archivedAt: l.archivedAt === undefined ? t.archivedAt : l.archivedAt === null ? null : date(l.archivedAt),
        pinnedAt: l.pinnedAt === undefined ? t.pinnedAt : l.pinnedAt === null ? null : date(l.pinnedAt),
        pinOrderKey: (l.pinOrderKey === undefined ? t.pinOrderKey : l.pinOrderKey) as Thread["pinOrderKey"],
        settledAt: l.settledAt === undefined ? t.settledAt : l.settledAt === null ? null : date(l.settledAt),
        unsettledAt: l.unsettledAt === undefined ? t.unsettledAt : l.unsettledAt === null ? null : date(l.unsettledAt),
        settledOverride: l.settledOverride === undefined ? t.settledOverride : l.settledOverride as Thread["settledOverride"],
        snoozedUntil: l.snoozedUntil === undefined ? t.snoozedUntil : l.snoozedUntil === null ? null : date(l.snoozedUntil),
        snoozedAt: l.snoozedAt === undefined ? t.snoozedAt : l.snoozedAt === null ? null : date(l.snoozedAt),
        lastSnoozeWakeAt: l.lastSnoozeWakeAt === undefined ? t.lastSnoozeWakeAt : l.lastSnoozeWakeAt === null ? null : date(l.lastSnoozeWakeAt),
        autoSettleDisabledAt: l.autoSettleDisabledAt === undefined ? t.autoSettleDisabledAt : l.autoSettleDisabledAt === null ? null : date(l.autoSettleDisabledAt),
        updatedAt: date(l.at) };
      event(s, l, "thread.metadata-updated", s.thread); break;
    }
    case "provider.switched": {
      if (!s.thread) throw new Error("provider.switched before thread.created or card");
      s.thread = { ...s.thread, providerInstanceId: l.providerInstanceId as Thread["providerInstanceId"], modelSelection: l.modelSelection as unknown as Thread["modelSelection"], updatedAt: date(l.at) };
      event(s, l, "thread.provider-switched", s.thread); break;
    }
    case "input.accepted":
      s.counters.inputs++; queueInput(s, l, { inputId: l.inputId, text: l.text, mode: l.mode, source: l.from, ...(l.attachments ? { attachments: l.attachments } : {}), at: l.at, starting: l.startsRun === true }); break;
    case "input.changed": {
      const q = s.inputs.get(l.inputId); if (!q) break;
      if (l.cancelled) { leaveQueue(s, l, l.inputId); break; }
      const next = { ...q, text: l.text ?? q.text, mode: l.mode ?? q.mode, starting: l.startsRun === false ? false : q.starting };
      s.inputs.set(l.inputId, next); inputMessage(s, l, next, null);
      if (q.starting !== next.starting) queueInput(s, l, next);
      if (l.position !== undefined) {
        const entries = [...s.inputs.entries()].filter(([id]) => id !== l.inputId);
        entries.splice(Math.max(0, Math.min(entries.length, l.position)), 0, [l.inputId, next]); s.inputs = new Map(entries);
        for (const [index, [id]] of entries.entries()) { const r = s.runs.get(queueRunId(id)); if (r) putRun(s, l, { ...r, queuePosition: index + 1 }); }
      } break;
    }
    case "input.steering": {
      const q = s.inputs.get(l.inputId); if (q) { s.pendingSteers.set(l.inputId, q); leaveQueue(s, l, l.inputId); } break;
    }
    case "input.delivered": {
      const q = s.pendingSteers.get(l.inputId) ?? s.inputs.get(l.inputId) ?? s.steered.get(l.inputId);
      s.pendingSteers.delete(l.inputId);
      if (l.outcome === "accepted") {
        if (q) { leaveQueue(s, l, l.inputId, "completed"); inputMessage(s, l, q, l.runId); if (l.as === "steer") s.steered.set(l.inputId, q); }
        if (l.as === "turn" && l.runId === s.activeRunId) s.reachedEngine = true;
      } else if (l.outcome === "declined") {
        if (q && !s.inputs.has(q.inputId)) queueInput(s, l, { ...q, mode: l.as === "steer" && s.steered.has(q.inputId) ? "followup" : q.mode });
        s.steered.delete(l.inputId); s.activeInputs = s.activeInputs.filter(id => id !== l.inputId);
      } else if (l.outcome === "refused") {
        leaveQueue(s, l, l.inputId); s.steered.delete(l.inputId); s.activeInputs = s.activeInputs.filter(id => id !== l.inputId);
      } else if (q) {
        leaveQueue(s, l, l.inputId); holdInput(s, l, `resend:${l.runId}`, q);
        s.activeInputs = s.activeInputs.filter(id => id !== l.inputId); s.snapshotRequired = true;
      } break;
    }
    case "run.started": {
      s.counters.runs++; s.activeRunId = l.runId; s.activeInputs = [...l.inputIds]; s.reachedEngine = false; s.steered.clear();
      const q = l.inputIds.map(id => s.inputs.get(id)).find(Boolean);
      const run = runFor(s, l.runId, q?.inputId ?? `goat2-run-input:${l.runId}`, l.at, "starting", ++s.ordinal);
      putNode(s, l, l.runId, "pending", l.at, null); putRun(s, l, run);
      for (const id of l.inputIds) { const input = s.inputs.get(id); if (input) { leaveQueue(s, l, id, "completed"); inputMessage(s, l, input, l.runId); s.inputs.set(id, input); } }
      break;
    }
    case "run.accepted": {
      const r = s.runs.get(l.runId); if (l.runId === s.activeRunId) s.reachedEngine = true;
      if (r) { putRun(s, l, { ...r, status: "running" }); putNode(s, l, l.runId, "running", iso(r.startedAt), null); } break;
    }
    case "run.finished": {
      const r = s.runs.get(l.runId); const status = l.outcome === "completed" ? "completed" : l.outcome === "failed" ? "failed" : "interrupted";
      if (r) { putRun(s, l, { ...r, status, completedAt: date(l.at) }); putNode(s, l, l.runId, status, iso(r.startedAt), l.at); }
      if (s.activeRunId === l.runId) {
        for (const id of s.activeInputs) {
          const q = s.inputs.get(id); if (!q) continue;
          if (s.reachedEngine) leaveQueue(s, l, id, "completed");
          else if (l.outcome === "unknown") { leaveQueue(s, l, id); holdInput(s, l, `resend:${l.runId}`, q); }
          else queueInput(s, l, q);
        }
        for (const q of s.pendingSteers.values()) holdInput(s, l, `resend:${l.runId}`, q);
        s.pendingSteers.clear(); s.activeRunId = null; s.activeInputs = []; s.reachedEngine = false;
      } break;
    }
    case "item.completed": {
      s.counters.items++;
      if (l.runId === s.activeRunId) s.reachedEngine = true;
      const item = asItem(l.item, l.runId); putItem(s, l, item);
      if (item.type === "approval_request") {
        const request = s.requests.get(item.requestId);
        if (request && request.kind !== item.requestKind) {
          const next = { ...request, kind: item.requestKind }; s.requests.set(next.id, next); event(s, l, "runtime-request.updated", next);
        }
      }
      if (item.type === "user_message" || item.type === "assistant_message") {
        const isUser = item.type === "user_message";
        putMessage(s, l, { id: item.messageId, threadId: item.threadId, runId: item.runId, nodeId: item.nodeId,
          role: isUser ? "user" : "assistant", createdBy: isUser ? item.createdBy : "agent", creationSource: isUser ? item.creationSource : "provider",
          text: item.text, attachments: item.attachments ?? [], streaming: isUser ? false : item.streaming, createdAt: item.startedAt ?? date(l.at), updatedAt: item.updatedAt });
      } break;
    }
    case "request.opened": if (l.kind !== "resend" && l.runId === s.activeRunId) s.reachedEngine = true; putRequest(s, l, l); break;
    case "request.resolved": {
      const question = s.items.get(`goat2-resend-question:${l.requestId}`);
      if (question?.type === "user_input_request") putItem(s, l, { ...question, status: "completed", completedAt: date(l.at), updatedAt: date(l.at) });
      const notice = s.items.get(`goat2-request-notice:${l.requestId}`);
      if (notice?.type === "system_notice") putItem(s, l, { ...notice, status: "completed", completedAt: date(l.at), updatedAt: date(l.at), message: `${notice.message} Resolution: ${l.outcome}.` });
      const old = s.requests.get(l.requestId);
      if (old) {
        const status = l.outcome === "expired" ? "expired" : l.outcome === "withdrawn" || l.outcome === "cancel" ? "cancelled" : "resolved";
        const decision = ["accept", "acceptForSession", "acceptAlways", "decline", "cancel"].includes(l.outcome) ? l.outcome : undefined;
        const updated = decodeRequest({ ...old, status, decision, feedback: l.text, answers: l.answers, createdAt: old.createdAt, resolvedAt: date(l.at) });
        s.requests.set(updated.id, updated); event(s, l, "runtime-request.updated", updated);
      }
      const held = s.held.get(l.requestId); if (held) { s.held.delete(l.requestId); if (l.outcome === "resend") for (const q of held.values()) queueInput(s, l, q); else if (l.outcome === "dropped") for (const q of held.values()) leaveQueue(s, l, q.inputId); } break;
    }
    case "checkpoint": {
      s.card = l.card; const prior = s.thread; s.thread = threadFrom(l.card, s.threadId, prior ? iso(prior.createdAt)! : l.at);
      event(s, l, "thread.metadata-updated", s.thread);
      for (const id of s.inputs.keys()) leaveQueue(s, l, id);
      for (const held of s.held.values()) for (const q of held.values()) leaveQueue(s, l, q.inputId);
      s.inputs.clear(); s.pendingSteers.clear(); s.steered.clear(); s.held.clear();
      for (const q of l.fold.queuedInputs) queueInput(s, l, { ...q, at: l.at, starting: l.fold.startingInputIds?.includes(q.inputId) ?? false });
      for (const q of l.fold.pendingSteers ?? []) s.pendingSteers.set(q.inputId, { ...q, at: l.at, starting: false });
      for (const q of l.fold.steeredInputs ?? []) s.steered.set(q.inputId, { ...q, at: l.at, starting: false });
      for (const h of l.fold.heldInputs) for (const q of h.inputs) holdInput(s, l, h.requestId, { ...q, at: l.at, starting: false });
      s.activeRunId = l.fold.activeRunId; s.activeInputs = [...l.fold.activeRunInputIds]; s.reachedEngine = l.fold.activeRunReachedEngine;
      s.runningChildren = new Set(l.fold.runningChildIds); s.counters = { ...l.fold.counters };
      if (s.activeRunId && !s.runs.has(s.activeRunId)) {
        const start = l.fold.activeRunStartedAt ?? l.at;
        const run = runFor(s, s.activeRunId, s.activeInputs[0] ?? `goat2-run-input:${s.activeRunId}`, start,
          s.reachedEngine ? "running" : "starting", ++s.ordinal);
        putNode(s, l, s.activeRunId, s.reachedEngine ? "running" : "pending", start, null); putRun(s, l, run);
      }
      const open = new Set(l.fold.openRequests.map(r => r.requestId));
      for (const [id, r] of s.requests) if (r.status === "pending" && !open.has(id)) s.requests.delete(id);
      for (const r of l.fold.openRequests) putRequest(s, l, r); s.snapshotRequired = true; break;
    }
    case "child.started": case "child.reported": case "user.notified": {
      // The log has no child provider/model. A notice preserves its identity and result
      // without inventing the fields required by v1's thread_created/subagent records.
      const child = l.type === "user.notified" ? null : l.childThreadId;
      if (l.type === "child.started") s.runningChildren.add(l.childThreadId);
      if (l.type === "child.reported") s.runningChildren.delete(l.childThreadId);
      const id = child ? `goat2-child:${child}` : `goat2-notice:${l.seq}`;
      const previous = s.items.get(id);
      const message = l.type === "child.started" ? `Child ${l.childThreadId} started: ${l.task}` :
        l.type === "child.reported" ? `Child ${l.childThreadId} ${l.status}: ${l.summary}` : l.text;
      const notice = decodeItem({ id, threadId: s.threadId, runId: null, nodeId: null, providerThreadId: null,
        providerTurnId: null, nativeItemRef: null, parentItemId: null, ordinal: previous?.ordinal ?? l.seq,
        status: "completed", title: null, startedAt: previous?.startedAt ?? date(l.at), completedAt: date(l.at),
        updatedAt: date(l.at), type: "system_notice", message, severity: "info" });
      putItem(s, l, notice); break;
    }
    default: s.snapshotRequired = true; break;
  }
  if (s.lastEvents.length) s.updatedAt = l.at;
  return s;
}
export function foldThread(threadId: string, lines: readonly LogLine[], card?: ThreadCard): ThreadFoldState {
  const state = initial(threadId, card); for (const line of lines) applyLine(state, line); return state;
}
// Copy-on-write view for a delta preview: ordinary line updates touch only their own
// keys. Enumeration is reserved for checkpoint replacement and queue reordering.
function forkMap<K, V>(base: Map<K, V>): Map<K, V> {
  const changed = new Map<K, V>(); const removed = new Set<K>();
  const combined = () => { const all = new Map(base); for (const key of removed) all.delete(key); for (const [k, v] of changed) all.set(k, v); return all; };
  return new Proxy(base, { get(target, property) {
    if (property === "get") return (key: K) => removed.has(key) ? undefined : changed.has(key) ? changed.get(key) : target.get(key);
    if (property === "has") return (key: K) => !removed.has(key) && (changed.has(key) || target.has(key));
    if (property === "set") return (key: K, value: V) => { removed.delete(key); changed.set(key, value); return target; };
    if (property === "delete") return (key: K) => { const had = !removed.has(key) && (changed.has(key) || target.has(key)); changed.delete(key); removed.add(key); return had; };
    if (property === "clear") return () => { changed.clear(); for (const key of target.keys()) removed.add(key); };
    if (property === "size") return combined().size;
    if (property === Symbol.iterator) return () => combined()[Symbol.iterator]();
    if (property === "keys" || property === "values" || property === "entries" || property === "forEach") {
      return (...args: unknown[]) => (combined()[property] as (...args: unknown[]) => unknown).apply(combined(), args);
    }
    return Reflect.get(target, property, target);
  } });
}
/** Calculate deltas without changing the accumulator. */
export function lineToEvents(s: ThreadFoldState, line: LogLine): { lineSeq: number; events: Event[]; snapshotRequired: boolean } {
  const copy: ThreadFoldState = { ...s, runs: forkMap(s.runs), nodes: forkMap(s.nodes), messages: forkMap(s.messages), items: forkMap(s.items),
    requests: forkMap(s.requests), inputs: forkMap(s.inputs), pendingSteers: forkMap(s.pendingSteers), steered: forkMap(s.steered),
    held: forkMap(s.held), activeInputs: [...s.activeInputs], runningChildren: new Set(s.runningChildren), counters: { ...s.counters }, lastEvents: [] };
  applyLine(copy, line); return { lineSeq: line.seq, events: copy.snapshotRequired ? [] : copy.lastEvents, snapshotRequired: copy.snapshotRequired };
}
export function toProjection(s: ThreadFoldState): OrchestrationV2ThreadProjection {
  if (!s.thread || !s.updatedAt) throw new Error("thread projection needs thread.created or a card");
  const runs = [...s.runs.values()]; const items = [...s.items.values()];
  const visible = items.filter(createOrchestrationV2TurnItemVisibility({ runs, attempts: [], items }))
    .sort((a, b) => a.ordinal - b.ordinal || String(a.id).localeCompare(String(b.id)))
    .map((item, position) => ({ position, visibility: "local" as const, sourceThreadId: item.threadId, sourceItemId: item.id, item }));
  return { thread: s.thread, runs, nodes: [...s.nodes.values()], runtimeRequests: [...s.requests.values()], messages: [...s.messages.values()],
    turnItems: items, visibleTurnItems: visible, updatedAt: date(s.updatedAt),
    // These missing entities degrade threadWorkflows, itemSupport and threadRelationships.
    attempts: [], providerSessions: [], providerThreads: [], providerTurns: [], subagents: [], plans: [], checkpointScopes: [], checkpoints: [], contextHandoffs: [], contextTransfers: [] };
}
