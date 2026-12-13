import { scopeThreadRef } from "@goat2/client-runtime/environment";
import { goatBotIngestInput } from "@goat2/client-runtime/state/channels";
import { runAtomCommand } from "@goat2/client-runtime/state/runtime";
import { hasGoat2ConfirmedClientRequestId } from "@goat2/client/thread-confirmation";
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
export async function sendUtterance(io: SpeechIO, text: string) {
  const { environmentId, threadId, botId } = io.target;
  const atom = liveThread(io.target);
  const before = appAtomRegistry.get(atom)?.projection;
  if (!before || before.thread.id !== threadId) throw new Error("Conversation unavailable");
  const known = new Set(before.messages.slice(-64).map((m) => m.id));
  const key = uuidv4();
  let inputId: string | undefined;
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
      // startTurn acknowledges a sequence. Wait for this exact command's echo before
      // binding its new user input to a run. Never speak an unrelated typed reply.
      if (!inputId) {
        if (
          !hasGoat2ConfirmedClientRequestId({
            environmentId,
            threadId,
            projection,
            clientRequestId: key,
          })
        )
          return;
        const candidates = messages.filter(
          (m) => m.role === "user" && !known.has(m.id) && m.text === text,
        );
        if (candidates.length > 1) return abort();
        inputId = candidates[0]?.id;
      }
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
