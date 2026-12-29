import type { Fold, InputSource, QueuedInput, RequestOpened, ThreadCard, TurnItem } from "@goat2/contracts-rs";
import type { ThreadView } from "./hostStore.ts";
import { askAnswer } from "./askAnswer.ts";
import { isKnownTurnItem } from "@goat2/contracts-rs";
import { exhaustiveDefault } from "./exhaustive.ts";
import { createQueueReplay, pendingQueuedInputs, queueRows } from "./queueFold.ts";
import { projectThreadBranches } from "./branchTree.ts";

export interface TranscriptUser { kind: "user"; key: string; inputId: string; text: string; at: string; clientRequestId: string; source: InputSource["kind"] }
export interface TranscriptBot { kind: "bot"; key: string; text: string; at: string; streaming: boolean; phase?: string }
export interface WorkStep { key: string; verb: string; detail: string; extra?: string; status: TurnItem["status"] }
export interface TranscriptWork { kind: "work"; key: string; runId: string; startedAt: string; finishedAt: string | null; outcome: string | null; steps: WorkStep[] }
export interface TranscriptChild { kind: "child"; key: string; childThreadId: string; task: string; at: string; reported: { status: string; summary: string; at: string } | null }
export interface TranscriptAsk { kind: "ask"; key: string; requestId: string; summary: string; at: string; answer: string | null }
export interface TranscriptSessionCleared { kind: "session_cleared"; key: string; seq: number; reason: "user_clear" | "bot_session_reset"; at: string }
export type TranscriptEntry = TranscriptUser | TranscriptBot | TranscriptWork | TranscriptChild | TranscriptAsk | TranscriptSessionCleared;
export { askAnswer } from "./askAnswer.ts";

export interface StartingInput extends QueuedInput {
  clientRequestId: string;
  hasClientRequestId?: boolean;
  at: string;
}

export interface SteeringInput extends StartingInput {
  phase: "accepted" | "sending";
}

export interface DerivedThread {
  entries: TranscriptEntry[];
  openRequests: RequestOpened[];
  queued: QueuedInput[];
  starting: StartingInput[];
  steering: SteeringInput[];
  activeRunId: string | null;
  activeRunStartedAt: string | null;
  acceptedClientRequestIds: Set<string>;
  lastRun: { startedAt: string; finishedAt: string | null; outcome: string | null } | null;
  requestItems: Record<string, TurnItem>;
}

function toolStep(item: TurnItem): WorkStep | null {
  // Scope key by (runId, itemId) since engines may reuse item ids across runs.
  const base = { key: item.runId === null ? item.id : item.runId + "/" + item.id, status: item.status };
  if (!isKnownTurnItem(item)) return null;
  // parity:exhaustive TurnItemKnown
  switch (item.type) {
    case "command_execution": {
      const failing = item.outputIndicatesFailure || (item.exitCode !== undefined && item.exitCode !== 0);
      return { ...base, verb: "Ran", detail: item.title ?? item.input, ...(failing ? { extra: "failed" } : {}) };
    }
    case "file_change": {
      const diff = item.additions !== undefined || item.deletions !== undefined
        ? `+${item.additions ?? 0} −${item.deletions ?? 0}` : undefined;
      return { ...base, verb: "Edited", detail: item.fileName, ...(diff ? { extra: diff } : {}) };
    }
    case "web_search":
      return { ...base, verb: "Searched", detail: item.title ?? (item.patterns ?? []).join(", ") };
    case "dynamic_tool":
      return { ...base, verb: item.toolName ?? "Tool", detail: item.toolSummary ?? item.title ?? "" };
    case "subagent":
      return { ...base, verb: "Started", detail: item.title ?? item.prompt };
    case "user_message":
    case "assistant_message":
    case "reasoning":
    case "proposed_plan":
    case "todo_list":
    case "user_input_request":
    case "approval_request":
    case "file_search":
    case "checkpoint":
    case "thread_created":
    case "compaction":
    case "handoff":
    case "system_notice":
    case "error":
    case "screen_cell":
    case "workspace_preparation":
      return null;
    default:
      return exhaustiveDefault(item, null);
  }
}

export const FENCED_TEXT = "This thread could not save its log. GOAT is trying again.";

export function presentFenced(card: ThreadCard): ThreadCard {
  if (card.fenced === undefined || card.fenced === null) return card;
  if (card.status === "failed" && card.needsYou === null && !card.openAsks && !card.openResends) return card;
  const { openAsks: _asks, openResends: _resends, ...rest } = card;
  return { ...rest, status: "failed", needsYou: null };
}

export function stoppedThread(d: DerivedThread, at: string): DerivedThread {
  return {
    ...d,
    entries: d.entries
      .filter((e) => !(e.kind === "bot" && e.streaming))
      .map((e) => (e.kind === "work" && e.finishedAt === null ? { ...e, finishedAt: at, outcome: "unknown" }
        : e.kind === "ask" && e.answer === null ? { ...e, answer: "not answered" } : e)),
    openRequests: [],
    queued: [],
    starting: [],
    steering: [],
    activeRunId: null,
    activeRunStartedAt: null,
    requestItems: {},
  };
}

interface AcceptedInfo {
  text: string;
  at: string;
  clientRequestId: string;
  source: TranscriptUser["source"];
  order: number;
}

function pendingIds(fold: Fold): Set<string> {
  return new Set(pendingQueuedInputs(fold).map((q) => q.inputId));
}

export function deriveThread(view: ThreadView | undefined): DerivedThread {
  const out: DerivedThread = {
    entries: [], openRequests: [], queued: [], starting: [], steering: [], activeRunId: null, activeRunStartedAt: null,
    acceptedClientRequestIds: new Set(), lastRun: null, requestItems: {},
  };
  if (!view) return out;
  // Preserve earliest known opened-at time since checkpoint folds carry no request timestamps.
  const requests = new Map<string, RequestOpened & { readonly at?: string }>();
  // Engine request IDs are provider-local; RequestOpened links the item by run and item ID.
  const requestItemsByRun = new Map<string, Map<string, TurnItem>>();
  const asks = new Map<string, TranscriptAsk>();
  const askRounds = new Map<string, number>();
  const ask = (r: RequestOpened, at: string) => {
    const existing = asks.get(r.requestId);
    if (existing && existing.answer === null) return;
    const round = existing ? (askRounds.get(r.requestId) ?? 1) + 1 : 1;
    askRounds.set(r.requestId, round);
    const key = round === 1 ? `ask-${r.requestId}` : `ask-${r.requestId}-${round}`;
    const a: TranscriptAsk = { kind: "ask", key, requestId: r.requestId, summary: r.summary.split("\n")[0] ?? "", at, answer: null };
    asks.set(r.requestId, a);
    out.entries.push(a);
  };
  const ownItem = (r: RequestOpened) => {
    if (r.item && (r.item.type === "approval_request" || r.item.type === "user_input_request")) out.requestItems[r.requestId] = r.item;
  };
  const firstSeq = view.lines[0]?.seq ?? 0;
  const replay = createQueueReplay({
    checkpointFold: firstSeq > 0 ? view.checkpointFold : null,
    checkpointFoldSeq: firstSeq - 1,
    lines: view.lines,
  });
  const delivered = new Set<string>();
  const foldRequests = new Set<string>();
  const pendingDelivered = new Set<string>();
  const accepted = new Map<string, AcceptedInfo>();
  let nextAcceptedOrder = 0;
  const shown = new Set<string>();
  const works = new Map<string, TranscriptWork>();
  const shownWorks = new Set<string>();
  const children = new Map<string, TranscriptChild>();

  const recordAccepted = (id: string, info: Omit<AcceptedInfo, "order">) => {
    const existing = accepted.get(id);
    const order = existing ? existing.order : nextAcceptedOrder++;
    accepted.set(id, { ...info, order });
  };
  const markDelivered = (id: string) => {
    delivered.add(id);
    if (!shown.has(id)) pendingDelivered.add(id);
  };
  const unmarkDelivered = (id: string) => {
    delivered.delete(id);
    pendingDelivered.delete(id);
  };
  const restoreFrom = (fold: Fold, at: string) => {
    const heldEntries = fold.heldInputs.flatMap((h) => h.inputs);
    for (const q of [...fold.queuedInputs, ...(fold.steeredInputs ?? []), ...(fold.pendingSteers ?? []), ...heldEntries]) {
      if (!accepted.has(q.inputId)) recordAccepted(q.inputId, { text: q.text, at, clientRequestId: "", source: q.source.kind });
    }
    for (const q of fold.steeredInputs ?? []) markDelivered(q.inputId);
    for (const r of fold.openRequests) { requests.set(r.requestId, { ...r, at: requests.get(r.requestId)?.at ?? at }); ask(r, at); ownItem(r); }
  };

  const visibleLineSeqs = projectThreadBranches(view.lines).visibleLineSeqs;
  for (const line of view.lines) {
    const step = replay.apply(line);
    if (step.seeded !== null) restoreFrom(step.seeded, line.at);
    const { before, after } = step;
    out.activeRunId = after.activeRunId;
    out.activeRunStartedAt = after.activeRunStartedAt ?? null;
    if (line.type === "checkpoint") {
      restoreFrom(line.fold, line.at);
      continue;
    }
    if (visibleLineSeqs !== null && !visibleLineSeqs.has(line.seq)) {
      continue;
    }
    // Fold-synthesized resend requests have no request.opened line yet; surface them here.
    if (line.type !== "request.opened" && after.openRequests !== before.openRequests && after.openRequests.length > 0) {
      for (const r of after.openRequests) {
        if (requests.has(r.requestId) || before.openRequests.some((b) => b.requestId === r.requestId)) continue;
        const at = r.openedAt ?? line.at;
        requests.set(r.requestId, { ...r, at });
        foldRequests.add(r.requestId);
        ask(r, at);
      }
    }
    if (
      after.queuedInputs.length > 0 &&
      (after.queuedInputs !== before.queuedInputs || after.activeRunInputIds !== before.activeRunInputIds)
    ) {
      const waitingBefore = pendingIds(before);
      for (const id of pendingIds(after)) if (!waitingBefore.has(id)) unmarkDelivered(id);
    }
    switch (line.type) {
      case "input.accepted": {
        const source = line.from.kind;
        recordAccepted(line.inputId, { text: line.text, at: line.at, clientRequestId: line.clientRequestId, source });
        out.acceptedClientRequestIds.add(line.clientRequestId);
        break;
      }
      case "input.changed": {
        if (line.cancelled !== true && line.text !== undefined && before.queuedInputs.some((q) => q.inputId === line.inputId)) {
          const a = accepted.get(line.inputId);
          if (a) a.text = line.text;
        }
        break;
      }
      case "input.delivered": {
        if (line.outcome === "accepted") markDelivered(line.inputId);
        break;
      }
      case "run.started": {
        for (const id of line.inputIds) markDelivered(id);
        works.set(line.runId, { kind: "work", key: `work-${line.runId}`, runId: line.runId, startedAt: line.at, finishedAt: null, outcome: null, steps: [] });
        break;
      }
      case "run.finished": {
        const w = works.get(line.runId);
        if (w) { w.finishedAt = line.at; w.outcome = line.outcome; out.lastRun = { startedAt: w.startedAt, finishedAt: line.at, outcome: line.outcome }; }
        break;
      }
      case "item.completed": {
        const item = line.item;
        if (isKnownTurnItem(item) && (item.type === "approval_request" || item.type === "user_input_request")) {
          let items = requestItemsByRun.get(line.runId);
          if (!items) { items = new Map(); requestItemsByRun.set(line.runId, items); }
          items.set(item.id, item);
          break;
        }
        if (isKnownTurnItem(item) && item.type === "assistant_message") {
          out.entries.push({ kind: "bot", key: line.runId + "/" + item.id, text: item.text, at: line.at, streaming: false, ...(item.phase ? { phase: item.phase } : {}) });
        } else {
          const step = toolStep(item);
          const w = works.get(line.runId);
          if (step && w) {
            if (!shownWorks.has(line.runId)) {
              shownWorks.add(line.runId);
              out.entries.push(w);
            }
            w.steps.push(step);
          }
        }
        break;
      }
      case "request.opened": {
        // Keep the fold's earlier openedAt when replacing a fold-synthesized request, updating its summary.
        const first = foldRequests.delete(line.requestId) ? requests.get(line.requestId) : undefined;
        requests.set(line.requestId, first?.at !== undefined ? { ...line, at: first.at } : line);
        const shownAsk = first !== undefined ? asks.get(line.requestId) : undefined;
        if (shownAsk) shownAsk.summary = line.summary.split("\n")[0] ?? "";
        ask(line, line.at);
        ownItem(line);
        break;
      }
      case "request.resolved": {
        const a = asks.get(line.requestId);
        if (a) a.answer = askAnswer(requests.get(line.requestId), line);
        requests.delete(line.requestId);
        foldRequests.delete(line.requestId);
        break;
      }
      case "child.started": {
        const c: TranscriptChild = { kind: "child", key: `child-${line.childThreadId}`, childThreadId: line.childThreadId, task: line.task, at: line.at, reported: null };
        children.set(line.childThreadId, c);
        out.entries.push(c);
        break;
      }
      case "child.reported": {
        const c = children.get(line.childThreadId);
        if (c) c.reported = { status: line.status, summary: line.summary, at: line.at };
        break;
      }
      case "session.cleared": {
        out.entries.push({
          kind: "session_cleared",
          key: `session-cleared-${line.seq}`,
          seq: line.seq,
          reason: line.reason,
          at: line.at,
        });
        break;
      }
      default:
        break;
    }
    if (pendingDelivered.size > 0) {
      if (pendingDelivered.size === 1) {
        for (const id of pendingDelivered) {
          if (shown.has(id)) {
            pendingDelivered.delete(id);
          } else {
            const a = accepted.get(id);
            if (a) {
              shown.add(id);
              pendingDelivered.delete(id);
              out.entries.push({ kind: "user", key: id, inputId: id, text: a.text, at: a.at, clientRequestId: a.clientRequestId, source: a.source });
            }
          }
        }
      } else {
        const ready: Array<{ id: string; a: AcceptedInfo }> = [];
        for (const id of pendingDelivered) {
          if (shown.has(id)) {
            pendingDelivered.delete(id);
            continue;
          }
          const a = accepted.get(id);
          if (a) ready.push({ id, a });
        }
        if (ready.length > 1) ready.sort((x, y) => x.a.order - y.a.order);
        for (const { id, a } of ready) {
          shown.add(id);
          pendingDelivered.delete(id);
          out.entries.push({ kind: "user", key: id, inputId: id, text: a.text, at: a.at, clientRequestId: a.clientRequestId, source: a.source });
        }
      }
    }
  }
  const finished = replay.finish();
  if (finished.seeded !== null) restoreFrom(finished.seeded, "");
  const queueFold = finished.fold;
  out.activeRunId = queueFold.activeRunId;
  out.activeRunStartedAt = queueFold.activeRunStartedAt ?? null;
  for (const itemId in view.streaming) {
    const text = view.streaming[itemId];
    if (text === undefined) continue;
    if ((view.streamKinds[itemId] ?? "assistant_text") !== "assistant_text") continue;
    out.entries.push({ kind: "bot", key: "stream-" + itemId, text, at: "", streaming: true });
  }
  out.openRequests = [...requests.values()];
  for (const request of out.openRequests) {
    if (request.runId && request.itemId) {
      const item = requestItemsByRun.get(request.runId)?.get(request.itemId);
      if (item) out.requestItems[request.requestId] = item;
    } else if (request.runId === null && request.itemId && !request.item) {
      // Agent asks outlive their caller's run: both identities must match, uniquely across runs.
      let match: TurnItem | undefined;
      let ambiguous = false;
      for (const items of requestItemsByRun.values()) {
        const item = items.get(request.itemId);
        if (!item || !isKnownTurnItem(item) || (item.type !== "approval_request" && item.type !== "user_input_request") || item.requestId !== request.requestId) continue;
        if (match) { ambiguous = true; break; }
        match = item;
      }
      if (match && !ambiguous) out.requestItems[request.requestId] = match;
    }
  }
  const withRequest = (q: QueuedInput): StartingInput => {
    const a = accepted.get(q.inputId);
    return {
      ...q,
      clientRequestId: a?.clientRequestId || q.inputId,
      ...(a?.clientRequestId ? { hasClientRequestId: true } : {}),
      at: a?.at ?? "",
    };
  };
  const rows = queueRows(queueFold);
  for (const pending of queueFold.pendingSteers ?? []) {
    if (out.activeRunId !== null && !delivered.has(pending.inputId)) out.steering.push({ ...withRequest(pending), phase: "sending" });
  }
  for (const q of rows.starting) out.starting.push(withRequest(q));
  for (const q of rows.queued) {
    out.queued.push(q);
    if (q.mode === "steer" && out.activeRunId !== null) out.steering.push({ ...withRequest(q), phase: "accepted" });
  }
  return out;
}

export function streamingEntries(view: Pick<ThreadView, "streaming" | "streamKinds">): TranscriptEntry[] {
  const out: TranscriptEntry[] = [];
  for (const itemId in view.streaming) {
    const text = view.streaming[itemId];
    if (text === undefined) continue;
    if ((view.streamKinds[itemId] ?? "assistant_text") !== "assistant_text") continue;
    out.push({ kind: "bot", key: "stream-" + itemId, text, at: "", streaming: true });
  }
  return out;
}
