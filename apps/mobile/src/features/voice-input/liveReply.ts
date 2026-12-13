import { scopeThreadRef } from "@goat2/client-runtime/environment";
import { goatBotIngestInput } from "@goat2/client-runtime/state/channels";
import { runAtomCommand } from "@goat2/client-runtime/state/runtime";
import { observePenInput } from "../../connection/penSocket";
import { CommandId, MessageId } from "@goat2/contracts";
import { uuidv4 } from "../../lib/uuid";
import { appAtomRegistry } from "../../state/atom-registry";
import { channelEnvironment } from "../../state/channels";
import { environmentThreadDetails, threadEnvironment } from "../../state/threads";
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
    // The mobile startTurn adapter drops the host input id. Register before
    // dispatch so a fast echo cannot race the RPC receipt.
    let accepted: ((value: string | null) => void) | undefined;
    const echo = new Promise<string | null>((resolve) => {
      accepted = resolve;
    });
    const unwatch = observePenInput(nodeId, threadId, key, (id) => accepted?.(id));
    const cancel = () => {
      clearTimeout(deadline);
      unwatch();
      accepted?.(null);
    };
    const deadline = setTimeout(cancel, 30_000);
    io.signal.addEventListener("abort", cancel, { once: true });
    try {
      const result = await runAtomCommand(appAtomRegistry, threadEnvironment.startTurn, {
        environmentId,
        input: {
          commandId: CommandId.make(key),
          threadId,
          creationSource: "mobile",
          message: { messageId: MessageId.make(key), role: "user", text, attachments: [] },
          runtimeMode: before.thread.runtimeMode,
          interactionMode: before.thread.interactionMode,
          dispatchMode: "queue",
          resendAfterSocketLoss: false,
        },
      });
      if (result._tag === "Failure") throw new Error("Thread refused voice");
      const id = await echo;
      if (!id) throw new Error("Voice input not confirmed");
      inputId = id;
    } finally {
      clearTimeout(deadline);
      io.signal.removeEventListener("abort", cancel);
      unwatch();
    }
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
    const read = () => {
      if (done || !io.valid()) return abort();
      const projection = appAtomRegistry.get(atom)?.projection;
      if (!projection) return;
      const messages = projection.messages.slice(-64);
      const sent = messages.find((m) => m.id === inputId && m.role === "user");
      if (!sent?.runId) return;
      const run = projection.runs.find((r) => r.id === sent.runId);
      const answer = messages.findLast((m) => m.runId === sent.runId && m.role === "assistant");
      if (answer && answer.text !== last) {
        last = answer.text;
        io.caption(last.slice(-500));
      }
      if (run?.status === "completed") finish(answer?.text.trim());
      else if (run && ["failed", "interrupted", "cancelled"].includes(run.status)) abort();
    };
    const deadline = setTimeout(abort, 180_000);
    const unsubscribe = appAtomRegistry.subscribe(atom, read);
    io.signal.addEventListener("abort", abort, { once: true });
    read();
  });
}
