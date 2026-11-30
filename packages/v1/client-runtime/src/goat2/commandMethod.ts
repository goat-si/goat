import { ORCHESTRATION_V2_WS_METHODS, OrchestrationV2DispatchCommandError, type OrchestrationV2Command } from "@goat/contracts";
import { Effect } from "effect";
import { Stream } from "effect";
import { subscribeGoat2Thread } from "./threadMethod.ts";
import { threadModels } from "./sessionState.ts";
import type { CommandBody } from "./frames.ts";
import { isGoat2FolderProjectId } from "./shellProjection.ts";
import { Goat2CommandError, Goat2ResultUnknownError, type makeGoat2Wire } from "./wire.ts";
type Wire = Effect.Success<ReturnType<typeof makeGoat2Wire>>;
export const isGoat2OutcomeUnknown = (cause: unknown): cause is Goat2ResultUnknownError => cause instanceof Goat2ResultUnknownError;
// v1 -> GOAT 2: message.dispatch -> send_input; runtime-request.respond -> resolve_request;
// thread.stop/run.interrupt -> stop_thread; archive/unarchive -> archive_thread;
// metadata.update (title) -> rename_thread; pin/unpin/pin.reorder -> pin_thread/unpin_thread/reorder_pinned_thread;
// settle/unsettle -> settle_thread/unsettle_thread; snooze/unsnooze -> snooze_thread/unsnooze_thread;
// auto-settle.set -> set_auto_settle; model-selection.set/provider.switch/runtime-mode.set -> change_thread;
// queued-run.edit/cancel -> edit_queued/cancel_queued; queued-message.promote-to-steer -> promote_to_steer;
// queue.resume -> resume_queue. All other commands are refused.
const queuedInput = (id: string) => id.startsWith("goat2-queued-input:") ? id.slice("goat2-queued-input:".length) : undefined;
function mapCommand(c: OrchestrationV2Command): CommandBody | undefined {
  switch (c.type) {
    case "message.dispatch": {
      if (c.attachments.length || c.context || c.guestMessageId || c.sourcePlanRef || c.dispatchMode.type === "defer_start") return;
      const mode = c.dispatchMode.type === "steer_active" ? "steer" : c.dispatchMode.type === "restart_active" ? "interrupt" : "followup";
      return { type: "send_input", threadId: c.threadId, text: c.text, mode };
    }
    case "runtime-request.respond": {
      if (c.attachmentsByQuestionId) return;
      if (c.requestId.startsWith("resend:") && c.answers) {
        const answer = c.answers["goat2-resend"];
        if (answer === "Resend" || answer === "Drop") return { type: "resolve_request", threadId: c.threadId, requestId: c.requestId, outcome: answer === "Resend" ? "resend" : "dropped" };
        return;
      }
      if (c.decision) return { type: "resolve_request", threadId: c.threadId, requestId: c.requestId, outcome: c.decision, ...(c.feedback !== undefined ? { text: c.feedback } : {}) };
      if (c.answers) return { type: "resolve_request", threadId: c.threadId, requestId: c.requestId, outcome: "answered", answers: c.answers as Record<string, import("@goat2/contracts-rs").JsonValue> };
      return;
    }
    case "thread.stop": case "run.interrupt": return { type: "stop_thread", threadId: c.threadId };
    case "thread.archive": case "thread.unarchive": return { type: "archive_thread", threadId: c.threadId, archived: c.type === "thread.archive" };
    case "thread.metadata.update": if (c.title && Object.keys(c).every(k => ["type", "commandId", "threadId", "title"].includes(k))) return { type: "rename_thread", threadId: c.threadId, title: c.title }; return;
    case "thread.pin": return { type: "pin_thread", threadId: c.threadId, ...(c.orderKey !== undefined ? { orderKey: c.orderKey } : {}) };
    case "thread.unpin": return { type: "unpin_thread", threadId: c.threadId };
    case "thread.pin.reorder": return { type: "reorder_pinned_thread", threadId: c.threadId, orderKey: c.orderKey };
    case "thread.settle": return { type: "settle_thread", threadId: c.threadId, ...(c.expectedLatestRunId ? { expectedLatestRunId: c.expectedLatestRunId } : {}) };
    case "thread.unsettle": return { type: "unsettle_thread", threadId: c.threadId };
    case "thread.snooze": return { type: "snooze_thread", threadId: c.threadId, snoozedUntil: c.snoozedUntil };
    case "thread.unsnooze": return { type: "unsnooze_thread", threadId: c.threadId };
    case "thread.auto-settle.set": return { type: "set_auto_settle", threadId: c.threadId, enabled: c.enabled };
    case "thread.runtime-mode.set": return { type: "change_thread", threadId: c.threadId, runtimeMode: c.runtimeMode };
    case "thread.model-selection.set": case "provider.switch": return { type: "change_thread", threadId: c.threadId, modelSelection: { instanceId: c.modelSelection.instanceId, model: c.modelSelection.model, ...(c.modelSelection.options ? { options: [...c.modelSelection.options] } : {}) } };
    case "queue.resume": return { type: "resume_queue", threadId: c.threadId };
    case "queued-run.edit": { const id = queuedInput(c.runId); if (!id || c.attachments || c.context) return; return { type: "edit_queued", threadId: c.threadId, inputId: id, text: c.text }; }
    case "queued-run.cancel": { const id = queuedInput(c.runId); if (!id) return; return { type: "cancel_queued", threadId: c.threadId, inputId: id }; }
    case "queued-message.promote-to-steer": { const id = queuedInput(c.queuedRunId); if (!id) return; return { type: "promote_to_steer", threadId: c.threadId, inputId: id }; }
    default: return;
  }
}
export function dispatchGoat2Command(wire: Wire, command: OrchestrationV2Command) {
  const fail = (message: string, cause?: unknown) => new OrchestrationV2DispatchCommandError({ commandId: command.commandId, commandType: command.type, message, ...(cause === undefined ? {} : { cause }) });
  if ("projectId" in command && isGoat2FolderProjectId(command.projectId)) return Effect.fail(fail("this folder is not a GOAT 2 project"));
  if (!command.commandId || command.commandId.length > 256) return Effect.fail(fail("Command ID must be 1–256 UTF-16 units on GOAT 2"));
  const body = mapCommand(command);
  if (!body) return Effect.fail(fail(`${command.type} is not on GOAT 2 yet`));
  const prepare = command.type === "message.dispatch" && command.modelSelection ? Effect.gen(function* () {
    const selection = command.modelSelection!;
    // The cards stream keeps each thread's model (sessionState.ts); replaying the thread is the rare fallback
    // for a thread the list has not shown yet.
    const known = threadModels(wire).get(command.threadId);
    const current = known ?? (yield* subscribeGoat2Thread(wire, { threadId: command.threadId }).pipe(
      Stream.filter((item) => item.kind === "snapshot"), Stream.take(1), Stream.runCollect, Effect.timeout("20 seconds"),
      Effect.flatMap((snapshots) => { const snapshot = snapshots[0]; return snapshot && snapshot.kind === "snapshot" ? Effect.succeed(snapshot.projection.thread.modelSelection) : Effect.fail(fail("Could not read the thread's current model")); }),
    ));
    if (current.instanceId === selection.instanceId && current.model === selection.model && JSON.stringify(current.options ?? []) === JSON.stringify(selection.options ?? [])) return;
    if (command.commandId.length > 250) return yield* Effect.fail(fail("Command ID is too long for the model change"));
    yield* wire.command({ type: "change_thread", threadId: command.threadId, modelSelection: { instanceId: selection.instanceId, model: selection.model, ...(selection.options ? { options: [...selection.options] } : {}) } }, { clientRequestId: `${command.commandId}:model` });
  }) : Effect.void;
  return prepare.pipe(Effect.andThen(wire.command(body, { clientRequestId: command.commandId })),
    // v1 stream sequences are local to each subscription; GOAT 2 has no comparable command sequence.
    Effect.as({ sequence: 0 }),
    Effect.mapError(error => error instanceof Goat2ResultUnknownError ? error : fail(error instanceof Goat2CommandError ? error.message : String(error), error)),
  );
}
export const registerGoat2CommandMethods = () => ({ [ORCHESTRATION_V2_WS_METHODS.dispatchCommand]: (wire: Wire, input: unknown) => dispatchGoat2Command(wire, input as OrchestrationV2Command) });
