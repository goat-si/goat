import { ORCHESTRATION_V2_WS_METHODS, type OrchestrationV2SubscribeThreadInput, type OrchestrationV2ThreadStreamItem } from "@goat/contracts";
import { Effect, Stream } from "effect";
import { makeThreadTextAppendEncoder } from "@goat/shared/threadTextAppend";
import type { LogLine, TurnItem } from "@goat2/contracts-rs";
import { applyLine, foldThread, toProjection } from "./threadProjection.ts";
import type { makeGoat2Wire } from "./wire.ts";

type Wire = Effect.Success<ReturnType<typeof makeGoat2Wire>>;

// This subscription is cursorless and replays the full log. Bounded snapshots,
// compact encodings, deduplicated bodies and deferred work are not used.
export function subscribeGoat2Thread(wire: Wire, input: OrchestrationV2SubscribeThreadInput): Stream.Stream<OrchestrationV2ThreadStreamItem, unknown> {
  return Stream.suspend(() => {
    let state = foldThread(input.threadId, []);
    let live = false, sequence = 0;
    let logSeq = 0;
    const running = new Map<string, { item: TurnItem; text: string; waiting: boolean }>();
    const completed = new Set<string>();
    const encode = makeThreadTextAppendEncoder();
    const snapshot = (): OrchestrationV2ThreadStreamItem => ({ kind: "snapshot", snapshotSequence: ++sequence, projection: toProjection(state) });
    const events = (): OrchestrationV2ThreadStreamItem[] => state.lastEvents.map(event => {
      const result: OrchestrationV2ThreadStreamItem = { kind: "event", sequence: ++sequence, event };
      return input.acceptTextAppends ? encode(result) : result;
    });
    const putRunning = (item: TurnItem) => {
      const counters = { ...state.counters }, reached = state.reachedEngine;
      applyLine(state, { v: 1, seq: logSeq, at: item.updatedAt, type: "item.completed", runId: item.runId ?? `thread:${input.threadId}`, item } as LogLine);
      state.counters = counters; state.reachedEngine = reached;
    };
    return wire.subscribe({ type: "subscribe_thread", threadId: input.threadId, after: null }).pipe(
      Stream.mapEffect(frame => Effect.gen(function* () {
        const out: OrchestrationV2ThreadStreamItem[] = [];
        if (frame.type === "thread_reset") { state = foldThread(input.threadId, []); live = false; running.clear(); completed.clear(); logSeq = 0; }
        else if (frame.type === "thread_event") {
          logSeq = frame.line.seq;
          if (frame.line.type === "item.completed") { running.delete(frame.line.item.id); completed.add(`${frame.line.runId}:${frame.line.item.id}`); }
          let removed = false;
          if (frame.line.type === "run.finished") for (const [id, value] of running) {
            if (value.item.runId !== frame.line.runId) continue;
            running.delete(id); state.items.delete(`goat2-item:${frame.line.runId}:${id}`);
            const staleItem = value.item;
            if (staleItem.type === "assistant_message" && "messageId" in staleItem && typeof staleItem.messageId === "string") state.messages.delete(staleItem.messageId);
            removed = true;
          }
          applyLine(state, frame.line);
          if (live) {
            if (state.snapshotRequired || removed) out.push(snapshot());
            else out.push(...events());
          }
        } else if (frame.type === "thread_caught_up") {
          live = true; out.push(snapshot(), { kind: "synchronized" });
          // A snapshot does not seed v1's append decoder; publish full items first.
          for (const value of running.values()) { putRunning(value.item); out.push(...events()); }
        } else if (frame.type === "item_started") {
          const item = frame.item;
          if (completed.has(`${item.runId}:${item.id}`)) return out;
          running.set(item.id, { item, text: "text" in item && typeof item.text === "string" ? item.text : "", waiting: false });
          putRunning(item); if (live) out.push(...events());
        } else if (frame.type === "text_append") {
          let value = running.get(frame.itemId);
          if (!value && (frame.offset === 0 || frame.replace) && state.activeRunId && (!frame.streamKind || ["assistant_text", "reasoning_text", "reasoning_summary_text"].includes(frame.streamKind)) && !completed.has(`${state.activeRunId}:${frame.itemId}`)) {
            const at = state.updatedAt!;
            const common = { id: frame.itemId, threadId: input.threadId, runId: state.activeRunId, providerThreadId: null, providerTurnId: null, nativeItemRef: null, parentItemId: null, ordinal: logSeq, status: "running" as const, title: null, startedAt: at, completedAt: null, updatedAt: at, text: "", streaming: true };
            const item: TurnItem = frame.streamKind?.startsWith("reasoning_") ? { ...common, type: "reasoning" } : { ...common, type: "assistant_message", messageId: `goat2-stream:${state.activeRunId}:${frame.itemId}` };
            value = { item, text: "", waiting: false }; running.set(frame.itemId, value);
          }
          if (!value || (value.item.type !== "assistant_message" && value.item.type !== "reasoning")) return out;
          if (frame.streamKind && !["assistant_text", "reasoning_text", "reasoning_summary_text"].includes(frame.streamKind)) return out;
          if (value.waiting && !frame.replace) return out;
          if (!frame.replace && frame.offset !== value.text.length) {
            value.waiting = true;
            yield* wire.send({ type: "resync_item", subId: frame.subId, itemId: frame.itemId });
            return out;
          }
          value.waiting = false; value.text = frame.replace ? frame.text : value.text + frame.text;
          value.item = { ...value.item, text: value.text, streaming: true } as TurnItem;
          putRunning(value.item); if (live) out.push(...events());
        }
        // thread_usage and agent_cursor have no matching v1 thread event.
        return out;
      })),
      Stream.flatMap(items => Stream.fromIterable(items)),
    );
  });
}

export const registerGoat2ThreadMethods = () => ({
  [ORCHESTRATION_V2_WS_METHODS.subscribeThread]: (wire: Wire, input: unknown) => subscribeGoat2Thread(wire, input as OrchestrationV2SubscribeThreadInput),
  [ORCHESTRATION_V2_WS_METHODS.getThreadProjection]: (wire: Wire, input: unknown) => subscribeGoat2Thread(wire, input as OrchestrationV2SubscribeThreadInput).pipe(
    Stream.filter((item): item is Extract<OrchestrationV2ThreadStreamItem, { kind: "snapshot" }> => item.kind === "snapshot"),
    Stream.take(1), Stream.runCollect, Effect.map(items => items[0]!.projection), Effect.timeout("20 seconds"),
  ),
});
