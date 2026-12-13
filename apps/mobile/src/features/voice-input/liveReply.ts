import { scopeThreadRef } from "@goat2/client-runtime/environment";
import { goatBotIngestInput } from "@goat2/client-runtime/state/channels";
import { runAtomCommand } from "@goat2/client-runtime/state/runtime";
import { startThreadTurnWithReceipt } from "../../state/startThreadTurnWithReceipt";
import { CommandId, MessageId } from "@goat2/contracts";
import { uuidv4 } from "../../lib/uuid";
import { appAtomRegistry } from "../../state/atom-registry";
import { channelEnvironment } from "../../state/channels";
import { environmentThreadDetails } from "../../state/threads";
import type { LiveTarget } from "../../state/liveCall";
import { checkCall, type SpeechIO } from "./liveSpeech";

export function liveThread(target: LiveTarget) {
  return environmentThreadDetails.threadAtom(scopeThreadRef(target.environmentId, target.threadId));
}

export function recentContext(target: LiveTarget) {
  const messages = appAtomRegistry.get(liveThread(target))?.projection.messages ?? [];
  return [
    {
      role: "user",
      text: JSON.stringify({ threadId: target.threadId, title: target.title.slice(0, 180) }),
    },
    ...messages
      .slice(-8)
      .filter((m) => !m.streaming && (m.role === "user" || m.role === "assistant"))
      .map((m) => ({ role: m.role, text: m.text.slice(-600) })),
  ];
}

// Voice turns never enter the editor, command parser, draft recovery or outbox.
export async function sendUtterance(io: SpeechIO, text: string, nodeId: string) {
  const { environmentId, threadId, botId } = io.target;
  const atom = liveThread(io.target);
  const before = appAtomRegistry.get(atom)?.projection;
  if (!before || before.thread.id !== threadId) throw new Error("Conversation unavailable");
  const key = uuidv4();
  let inputId: string;
  checkCall(io);
  if (botId) {
    const result = await runAtomCommand(appAtomRegistry, channelEnvironment.ingest, {
      environmentId,
      input: goatBotIngestInput({
        bot: { environmentId, threadId },
        text,
        clientMessageId: key,
        receivedAt: new Date().toISOString(),
      }),
    });
    if (result._tag === "Failure" || result.value.state === "rejected")
      throw new Error("Bot refused voice");
    inputId = result.value.inputId;
  } else {
    inputId = await startThreadTurnWithReceipt(environmentId, nodeId, io.signal, {
      commandId: CommandId.make(key),
      threadId,
      creationSource: "mobile",
      message: { messageId: MessageId.make(key), role: "user", text, attachments: [] },
      runtimeMode: before.thread.runtimeMode,
      interactionMode: before.thread.interactionMode,
      dispatchMode: "queue",
      resendAfterSocketLoss: false,
    });
  }
  checkCall(io);
  return new Promise<string>((resolve, reject) => {
    let done = false;
    let last = "";
    const finish = (reply?: string) => {
      if (done) return;
      done = true;
      clearTimeout(deadline);
      unsubscribe();
      io.signal.removeEventListener("abort", abort);
      if (reply) resolve(reply);
      else reject(new Error("Voice reply unavailable"));
    };
    const abort = () => finish();
    // Bound a missing projection, never the duration of a queued or active
    // turn. When a queue placeholder becomes a run, its id can change.
    let deadline: ReturnType<typeof setTimeout> | undefined;
    const waitForProjection = () => {
      deadline ??= setTimeout(abort, 180_000);
    };
    const read = () => {
      if (done || !io.valid()) return abort();
      const projection = appAtomRegistry.get(atom)?.projection;
      if (!projection) return waitForProjection();
      const sent = projection.messages.findLast((m) => m.id === inputId && m.role === "user");
      const run = projection.runs.findLast(
        (r) => r.id === sent?.runId || r.userMessageId === inputId,
      );
      if (!run) return waitForProjection();
      clearTimeout(deadline);
      deadline = undefined;
      const answer = projection.messages.findLast(
        (m) => m.runId === run.id && m.role === "assistant",
      );
      if (answer && answer.text !== last) {
        last = answer.text;
        io.caption(last.slice(-500));
      }
      switch (run.status) {
        case "queued":
        case "preparing":
        case "starting":
        case "running":
        case "waiting":
          return;
        case "completed":
          return finish(answer?.text.trim());
        default:
          return abort();
      }
    };
    const unsubscribe = appAtomRegistry.subscribe(atom, read);
    io.signal.addEventListener("abort", abort, { once: true });
    read();
  });
}
