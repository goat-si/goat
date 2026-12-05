// Derived transcript view and fenced-thread presentation (extracted from store.ts to keep files modular).
import type { Fold, QueuedInput, RequestOpened, ThreadCard, TurnItem } from "./wire.ts";
import type { ThreadView } from "./store.ts";
import { askAnswer } from "./askAnswer.ts";
import { isKnownTurnItem } from "@goat2/contracts-rs";

export interface TranscriptUser { kind: "user"; key: string; inputId: string; text: string; at: string; clientRequestId: string; source: "user" | "system" | "child" | "slack" }
export interface TranscriptBot { kind: "bot"; key: string; text: string; at: string; streaming: boolean }
export interface WorkStep { key: string; verb: string; detail: string; extra?: string; status: TurnItem["status"] }
export interface TranscriptWork { kind: "work"; key: string; runId: string; startedAt: string; finishedAt: string | null; outcome: string | null; steps: WorkStep[] }
export interface TranscriptChild { kind: "child"; key: string; childThreadId: string; task: string; at: string; reported: { status: string; summary: string; at: string } | null }
/** One quiet line per ask (docs/structure/70): "waiting" until request.resolved, then the answer. */
export interface TranscriptAsk { kind: "ask"; key: string; requestId: string; summary: string; at: string; answer: string | null }
export type TranscriptEntry = TranscriptUser | TranscriptBot | TranscriptWork | TranscriptChild | TranscriptAsk;
export { askAnswer } from "./askAnswer.ts";

/** An input the host admitted to start the next run; clientRequestId keys its row like the outbox row it replaces. */
export interface StartingInput extends QueuedInput {
  clientRequestId: string;
  hasClientRequestId?: boolean;
  at: string;
}

/** A steer on its way into the active run. "accepted": still queued, mode steer, while a run is active (the host writes
 * input.steering right after input.accepted unless it keeps the steer for the next turn); "sending": between
 * input.steering and the engine's answer (input.delivered). */
export interface SteeringInput extends StartingInput {
  phase: "accepted" | "sending";
}

export interface DerivedThread {
  entries: TranscriptEntry[];
  openRequests: RequestOpened[];
  /** Inputs accepted but not delivered that the host reports waiting, in queue order (v1 queue parity). Only these
   * render as queue rows. */
  queued: QueuedInput[];
  /** Inputs the host admitted to start the next run right away (input.accepted startsRun, not withdrawn) that no run
   * carries yet: the start of the next run, never queue rows (v1 shows them as its optimistic user message). */
  starting: StartingInput[];
  /** Steers on their way into the active run (see SteeringInput). An "accepted" one is also in queued: the surface
   * decides how long it stays out of the queue banner (host/steerHandoff.ts). */
  steering: SteeringInput[];
  activeRunId: string | null;
  activeRunStartedAt: string | null;
  /** clientRequestIds seen in input.accepted (settles outbox entries). */
  acceptedClientRequestIds: Set<string>;
  lastRun: { startedAt: string; finishedAt: string | null; outcome: string | null } | null;
  /** Waiting approval_request / user_input_request items by requestId (the choices to render). */
  requestItems: Record<string, TurnItem>;
}

function toolStep(item: TurnItem): WorkStep | null {
  // (runId, itemId): an engine may reuse an item id in a later run (owner P1 2026-11-30).
  const base = { key: item.runId === null ? item.id : item.runId + "/" + item.id, status: item.status };
  // An item type this build does not know is no step (G35, owner 2026-12-01: no "Item" rows), as v1's decoder skips
  // unknown members (ForwardCompatibleUnionArray, orchestrationV2.ts:1698 @916b5ccc1b2) and the v1 timeline seam does
  // (projectThread.ts shownAsRow). screen_cell is known and falls to the default below: it shows on its screen-run call.
  if (!isKnownTurnItem(item)) return null;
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
    default:
      return null;
  }
}

/** What a fenced thread's notice says (lane C C5-3: the host stopped writing it after a failed log write). */
export const FENCED_TEXT = "This thread stopped writing. Restart GOAT to continue.";

/** A fenced card as every surface should read it (lane C C5-3): stopped (failed) with nothing waiting on the person,
 * whatever its possibly stale fields say; fenced stays on it. Other cards are returned as they are. */
export function presentFenced(card: ThreadCard): ThreadCard {
  if (card.fenced === undefined || card.fenced === null) return card;
  if (card.status === "failed" && card.needsYou === null && !card.openAsks && !card.openResends) return card;
  const { openAsks: _asks, openResends: _resends, ...rest } = card;
  return { ...rest, status: "failed", needsYou: null };
}

/** A fenced thread's transcript (lane C C5-3): its open run ends where the log stops, nothing is queued, starting or
 * waiting on the person, and no text streams. */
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

export function deriveThread(view: ThreadView | undefined): DerivedThread {
  const out: DerivedThread = {
    entries: [], openRequests: [], queued: [], starting: [], steering: [], activeRunId: null, activeRunStartedAt: null,
    acceptedClientRequestIds: new Set(), lastRun: null, requestItems: {},
  };
  if (!view) return out;
  // Each open request with the time it was opened (a request.opened line's at). A checkpoint's fold carries no time, so a
  // request first seen there keeps the earlier time if known, else the checkpoint's (inbox and dock order, docs/structure/71 §4).
  const requests = new Map<string, RequestOpened & { readonly at?: string }>();
  // Engine request IDs are provider-local; RequestOpened links the item by run and item ID.
  const requestItemsByRun = new Map<string, Map<string, TurnItem>>();
  const asks = new Map<string, TranscriptAsk>();
  const ask = (r: RequestOpened, at: string) => {
    if (asks.has(r.requestId)) return;
    const a: TranscriptAsk = { kind: "ask", key: `ask-${r.requestId}`, requestId: r.requestId, summary: r.summary.split("\n")[0] ?? "", at, answer: null };
    asks.set(r.requestId, a);
    out.entries.push(a);
  };
  // A request with no run (an engine's runless ask) carries its waiting item itself (RequestOpened.item).
  const ownItem = (r: RequestOpened) => {
    if (r.item && (r.item.type === "approval_request" || r.item.type === "user_input_request")) out.requestItems[r.requestId] = r.item;
  };
  // Queue state: start from the checkpoint fold, then fold later lines (matching contracts Fold.ts rules).
  let queue: QueuedInput[] = [];
  const queueById = new Map<string, QueuedInput>();
  // Host-reported starts (fold startingInputIds, input.accepted startsRun) not withdrawn by input.changed.
  let starting = new Set<string>();
  // Steers between input.steering and input.delivered {as: steer}.
  const pendingSteers = new Map<string, { readonly runId: string | null; readonly input: QueuedInput }>();
  // Steers accepted by the engine in the active run (a later declined/cancelled steer returns to queue end as followup).
  const steeredInputs = new Map<string, QueuedInput>();
  // Ambiguous inputs held behind resend:<runId> requests until request.resolved (resend / dropped).
  const heldByRequest = new Map<string, QueuedInput[]>();
  let activeRunInputs: QueuedInput[] = [];
  let activeRunReachedEngine = false;
  const delivered = new Set<string>();
  // Delivered inputs not yet emitted as TranscriptUser entries: checked in O(1) per line instead of scanning all accepted.
  const pendingDelivered = new Set<string>();
  const accepted = new Map<string, AcceptedInfo>();
  let nextAcceptedOrder = 0;
  const shown = new Set<string>();
  const works = new Map<string, TranscriptWork>();
  // Tracks which runIds already have their TranscriptWork entry pushed into out.entries (O(1) instead of includes()).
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
  const resetQueue = (items: readonly QueuedInput[]) => {
    queue = [];
    queueById.clear();
    for (const q of items) {
      if (queueById.has(q.inputId)) continue;
      queueById.set(q.inputId, q);
      queue.push(q);
    }
  };
  const queuePush = (entry: QueuedInput) => {
    if (queueById.has(entry.inputId)) return;
    queueById.set(entry.inputId, entry);
    queue.push(entry);
  };
  const queueUnshift = (entry: QueuedInput) => {
    if (queueById.has(entry.inputId)) return;
    queueById.set(entry.inputId, entry);
    queue.unshift(entry);
  };
  const queuePrependAll = (entries: QueuedInput[]) => {
    if (entries.length === 0) return;
    const unique: QueuedInput[] = [];
    for (const entry of entries) {
      if (queueById.has(entry.inputId)) continue;
      queueById.set(entry.inputId, entry);
      unique.push(entry);
    }
    if (unique.length > 0) queue = [...unique, ...queue];
  };
  const takeFromQueue = (inputId: string): QueuedInput | undefined => {
    if (!queueById.delete(inputId)) return undefined;
    const idx = queue.findIndex((q) => q.inputId === inputId);
    if (idx < 0) return undefined;
    return queue.splice(idx, 1)[0];
  };
  const fallbackInput = (inputId: string): QueuedInput | undefined => {
    const a = accepted.get(inputId);
    if (!a) return undefined;
    return { inputId, text: a.text, mode: "followup", source: { kind: a.source } as QueuedInput["source"] };
  };
  const takePendingSteer = (inputId: string): QueuedInput | undefined => {
    const pending = pendingSteers.get(inputId);
    if (!pending) return undefined;
    pendingSteers.delete(inputId);
    return pending.input;
  };
  // Matches crates/goat2-thread-store/src/fold.rs ensure_resend: ensures resend:<runId> exists in open requests and
  // heldByRequest (covers restart settlement / unknown delivery where no request.opened line was logged).
  const ensureResend = (runId: string, at: string): QueuedInput[] => {
    const requestId = `resend:${runId}`;
    if (!requests.has(requestId)) {
      const synthetic: RequestOpened & { readonly at?: string } = {
        requestId,
        runId,
        itemId: null,
        kind: "resend",
        summary: `Run ${runId} may not have reached the engine. Resend or drop it.`,
        at,
      };
      requests.set(requestId, synthetic);
      ask(synthetic, at);
    }
    let list = heldByRequest.get(requestId);
    if (!list) {
      list = [];
      heldByRequest.set(requestId, list);
    }
    return list;
  };
  const holdForRun = (runId: string, at: string, entry: QueuedInput) => {
    const list = ensureResend(runId, at);
    if (!list.some((item) => item.inputId === entry.inputId)) list.push(entry);
  };

  const fold: Fold | null = view.checkpointFold;
  const firstSeq = view.lines[0]?.seq ?? 0;
  let sawCheckpoint = false;

  for (const line of view.lines) {
    if (line.type === "checkpoint") {
      sawCheckpoint = true;
      // A checkpoint carries the fold as of its seq; it replaces anything folded so far for these fields.
      resetQueue(line.fold.queuedInputs);
      starting = new Set(line.fold.startingInputIds ?? []);
      pendingSteers.clear();
      steeredInputs.clear();
      heldByRequest.clear();
      activeRunReachedEngine = line.fold.activeRunReachedEngine;
      // Replay starts here, so inputs accepted earlier are known only from the fold: a queued one may start a later
      // run, a steered one already reached the active run, a pending steer is in flight, a held one awaits resend/drop.
      const heldEntries = line.fold.heldInputs.flatMap((h) => h.inputs);
      for (const q of [...line.fold.queuedInputs, ...(line.fold.steeredInputs ?? []), ...(line.fold.pendingSteers ?? []), ...heldEntries]) {
        if (!accepted.has(q.inputId)) recordAccepted(q.inputId, { text: q.text, at: line.at, clientRequestId: "", source: q.source.kind });
      }
      for (const q of line.fold.steeredInputs ?? []) {
        steeredInputs.set(q.inputId, q);
        markDelivered(q.inputId);
      }
      for (const q of line.fold.pendingSteers ?? []) {
        pendingSteers.set(q.inputId, { runId: line.fold.activeRunId, input: q });
      }
      for (const h of line.fold.heldInputs) {
        heldByRequest.set(h.requestId, [...h.inputs]);
      }
      activeRunInputs = [];
      for (const id of line.fold.activeRunInputIds) {
        const entry = queueById.get(id) ?? fallbackInput(id);
        if (entry) activeRunInputs.push(entry);
      }
      for (const r of line.fold.openRequests) { requests.set(r.requestId, { ...r, at: requests.get(r.requestId)?.at ?? line.at }); ask(r, line.at); ownItem(r); }
      out.activeRunId = line.fold.activeRunId;
      continue;
    }
    switch (line.type) {
      case "input.accepted": {
        const source = line.from.kind;
        recordAccepted(line.inputId, { text: line.text, at: line.at, clientRequestId: line.clientRequestId, source });
        out.acceptedClientRequestIds.add(line.clientRequestId);
        if (!queueById.has(line.inputId)) {
          if (line.startsRun === true) starting.add(line.inputId);
          queuePush({
            inputId: line.inputId,
            text: line.text,
            mode: line.mode,
            source: line.from,
            ...(line.attachments ? { attachments: line.attachments } : {}),
            ...(line.contextRecords ? { contextRecords: line.contextRecords } : {}),
          });
        }
        break;
      }
      case "input.changed": {
        if (line.startsRun === false || line.cancelled) starting.delete(line.inputId);
        if (line.cancelled) {
          takeFromQueue(line.inputId);
          pendingSteers.delete(line.inputId);
          steeredInputs.delete(line.inputId);
          break;
        }
        if (!queueById.has(line.inputId)) break;
        const i = queue.findIndex((q) => q.inputId === line.inputId);
        if (i < 0) break;
        const existing = queue[i];
        if (!existing) break;
        const q = { ...existing };
        if (line.text !== undefined) { q.text = line.text; const a = accepted.get(q.inputId); if (a) a.text = line.text; }
        if (line.mode !== undefined) q.mode = line.mode;
        queueById.set(q.inputId, q);
        queue.splice(i, 1);
        const pos = line.position !== undefined ? Math.max(0, Math.min(line.position, queue.length)) : i;
        queue.splice(pos, 0, q);
        break;
      }
      case "input.steering": {
        starting.delete(line.inputId);
        const entry = takeFromQueue(line.inputId) ?? fallbackInput(line.inputId);
        if (entry) pendingSteers.set(line.inputId, { runId: line.runId, input: entry });
        break;
      }
      case "input.steer_read": {
        steeredInputs.delete(line.inputId);
        break;
      }
      case "input.delivered": {
        starting.delete(line.inputId);
        if (line.outcome === "accepted") {
          const entry = line.as === "steer"
            ? (takePendingSteer(line.inputId) ?? takeFromQueue(line.inputId) ?? fallbackInput(line.inputId))
            : (takeFromQueue(line.inputId) ?? fallbackInput(line.inputId));
          if (line.as === "steer" && entry) steeredInputs.set(line.inputId, entry);
          if (line.as !== "steer" && line.runId === out.activeRunId) activeRunReachedEngine = true;
          markDelivered(line.inputId);
        } else if (line.outcome === "refused") {
          if (activeRunInputs.length > 0) activeRunInputs = activeRunInputs.filter((q) => q.inputId !== line.inputId);
          takeFromQueue(line.inputId);
          if (line.as === "steer") takePendingSteer(line.inputId);
          steeredInputs.delete(line.inputId);
        } else if (line.outcome === "declined") {
          const carried = activeRunInputs.find((q) => q.inputId === line.inputId);
          if (carried) activeRunInputs = activeRunInputs.filter((q) => q.inputId !== line.inputId);
          if (line.as === "steer") {
            const pending = takePendingSteer(line.inputId);
            if (pending) {
              queueUnshift(pending);
            } else if (!queueById.has(line.inputId)) {
              const steered = steeredInputs.get(line.inputId);
              if (steered) {
                steeredInputs.delete(line.inputId);
                unmarkDelivered(line.inputId);
                queuePush({ ...steered, mode: "followup" });
              }
            }
          } else if (carried) {
            unmarkDelivered(line.inputId);
            queueUnshift(carried);
          }
        } else {
          // DeliveryOutcome::KnownUnknown | Unknown(_) (fold.rs:451-464): only a steer outcome settles a pending steer.
          const carried = activeRunInputs.find((q) => q.inputId === line.inputId);
          if (carried) activeRunInputs = activeRunInputs.filter((q) => q.inputId !== line.inputId);
          const entry = line.as === "steer"
            ? (takePendingSteer(line.inputId) ?? takeFromQueue(line.inputId))
            : (takeFromQueue(line.inputId) ?? carried);
          if (entry) holdForRun(line.runId, line.at, entry);
        }
        break;
      }
      case "run.accepted":
        if (line.runId === out.activeRunId) activeRunReachedEngine = true;
        break;
      case "run.started": {
        out.activeRunId = line.runId;
        out.activeRunStartedAt = line.at;
        steeredInputs.clear();
        activeRunReachedEngine = false;
        activeRunInputs = [];
        for (const id of line.inputIds) {
          starting.delete(id);
          const entry = queueById.get(id) ?? fallbackInput(id);
          if (entry) activeRunInputs.push(entry);
          markDelivered(id);
        }
        works.set(line.runId, { kind: "work", key: `work-${line.runId}`, runId: line.runId, startedAt: line.at, finishedAt: null, outcome: null, steps: [] });
        break;
      }
      case "run.finished": {
        if (out.activeRunId === line.runId) {
          const runInputs = activeRunInputs;
          const resendOpen = requests.has(`resend:${line.runId}`);
          const isUnknownOutcome =
            line.outcome !== "completed" && line.outcome !== "failed" && line.outcome !== "interrupted";
          if (activeRunReachedEngine) {
            for (const entry of runInputs) takeFromQueue(entry.inputId);
          } else if (isUnknownOutcome || resendOpen) {
            for (const entry of runInputs) {
              const taken = takeFromQueue(entry.inputId) ?? entry;
              holdForRun(line.runId, line.at, taken);
            }
          } else if (runInputs.length > 0) {
            // Matches fold.rs:572-585: a non-unknown run that never reached the engine with no resend request keeps
            // its inputs queued instead of dropping them.
            const restored: QueuedInput[] = [];
            for (const entry of runInputs) {
              unmarkDelivered(entry.inputId);
              if (!queueById.has(entry.inputId)) restored.push(entry);
            }
            queuePrependAll(restored);
          }
          if (isUnknownOutcome) ensureResend(line.runId, line.at);
          if (pendingSteers.size > 0) {
            for (const pending of pendingSteers.values()) {
              holdForRun(line.runId, line.at, pending.input);
            }
            pendingSteers.clear();
          }
          out.activeRunId = null;
          out.activeRunStartedAt = null;
          activeRunInputs = [];
          activeRunReachedEngine = false;
        }
        const w = works.get(line.runId);
        if (w) { w.finishedAt = line.at; w.outcome = line.outcome; out.lastRun = { startedAt: w.startedAt, finishedAt: line.at, outcome: line.outcome }; }
        break;
      }
      case "item.completed": {
        if (line.runId === out.activeRunId) activeRunReachedEngine = true;
        const item = line.item;
        if (isKnownTurnItem(item) && (item.type === "approval_request" || item.type === "user_input_request")) {
          let items = requestItemsByRun.get(line.runId);
          if (!items) { items = new Map(); requestItemsByRun.set(line.runId, items); }
          items.set(item.id, item);
          break;
        }
        if (isKnownTurnItem(item) && item.type === "assistant_message") {
          out.entries.push({ kind: "bot", key: line.runId + "/" + item.id, text: item.text, at: line.at, streaming: false });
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
      case "request.opened":
        // Matches fold.rs:497-503: only engine requests (not the host's own resend request) prove the run reached engine.
        if (line.kind !== "resend" && line.runId && line.runId === out.activeRunId) activeRunReachedEngine = true;
        requests.set(line.requestId, line);
        ask(line, line.at);
        ownItem(line);
        break;
      case "request.resolved": {
        const a = asks.get(line.requestId);
        if (a) a.answer = askAnswer(requests.get(line.requestId), line);
        requests.delete(line.requestId);
        const held = heldByRequest.get(line.requestId);
        if (held) {
          heldByRequest.delete(line.requestId);
          if (line.outcome === "resend") {
            const restored: QueuedInput[] = [];
            for (const entry of held) {
              unmarkDelivered(entry.inputId);
              if (!queueById.has(entry.inputId)) restored.push(entry);
            }
            queuePrependAll(restored);
          }
        }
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
      default:
        break;
    }
    // A user/system input shows in the transcript once it reached a run (O(1) fast path when nothing newly delivered).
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
              takeFromQueue(id);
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
          takeFromQueue(id);
          out.entries.push({ kind: "user", key: id, inputId: id, text: a.text, at: a.at, clientRequestId: a.clientRequestId, source: a.source });
        }
      }
    }
  }
  if (fold && firstSeq > 0 && !sawCheckpoint) {
    queue = [...fold.queuedInputs];
    starting = new Set(fold.startingInputIds ?? []);
  }
  // Streaming text for unfinished items goes last, as a live bot entry.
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
  for (const pending of pendingSteers.values()) {
    if (out.activeRunId !== null && !delivered.has(pending.input.inputId)) out.steering.push({ ...withRequest(pending.input), phase: "sending" });
  }
  for (const q of queue) {
    if (delivered.has(q.inputId)) continue;
    if (starting.has(q.inputId)) {
      out.starting.push(withRequest(q));
    } else {
      out.queued.push(q);
      if (q.mode === "steer" && out.activeRunId !== null) out.steering.push({ ...withRequest(q), phase: "accepted" });
    }
  }
  return out;
}

/** Live bot entries for unfinished answer text (deriveThread puts them last). Only answer text is the bot speaking;
 * reasoning, plans and command output are work. */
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
