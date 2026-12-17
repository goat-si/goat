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
import { liveNow } from "../../state/liveTimeline";
import { checkCall, LiveFailure, type SpeechIO } from "./liveSpeech";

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

const QUIET = new Set([
  "user_message",
  "assistant_message",
  "reasoning",
  "notification",
  "human_handoff",
  "approval_request",
]);
const oneLine = (value: unknown) =>
  typeof value === "string" ? value.replace(/\s+/gu, " ").trim().slice(0, 80) : "";
/** The last five things the run did, as plain one-line data. Never interpreted, never executed. */
export function liveRunSteps(items: readonly unknown[] | undefined, runId: string): string[] {
  const steps: string[] = [];
  for (const raw of items ?? []) {
    const item = raw as {
      readonly type?: unknown;
      readonly runId?: unknown;
      readonly title?: unknown;
      readonly input?: unknown;
      readonly fileName?: unknown;
      readonly pattern?: unknown;
    };
    if (item.runId !== runId || typeof item.type !== "string" || QUIET.has(item.type)) continue;
    const label =
      oneLine(item.title) || oneLine(item.input) || oneLine(item.fileName) || oneLine(item.pattern);
    if (label && steps.at(-1) !== label) steps.push(label);
  }
  return steps.slice(-5);
}

// Voice turns bypass the command parser and outbox. A Hub refusal keeps the utterance as a draft.
// Resolves with the spoken answer, or null when the run ended without one.
export async function sendUtterance(io: SpeechIO, text: string, nodeId: string) {
  const { environmentId, threadId, botId } = io.target;
  const atom = liveThread(io.target);
  const before = appAtomRegistry.get(atom)?.projection;
  if (!before || before.thread.id !== threadId) throw new LiveFailure("host_offline");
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
      throw new LiveFailure("not_allowed");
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
  // The input receipt names the reply and its card: a queued run can change its id.
  const replyId = "reply:" + inputId;
  const started = liveNow();
  let revision = 0;
  let shown = "";
  const card = (state: "running" | "done" | "failed", steps: readonly string[]) => {
    const step = steps.at(-1);
    const signature = state + "\n" + steps.join("\n");
    if (signature === shown) return;
    shown = signature;
    io.transcript({
      kind: "activity",
      activity: {
        kind: "activity",
        id: "run:" + inputId,
        revision: ++revision,
        activity: "thread_send",
        state,
        title: {
          key: "live.card.thread." + state,
          params: { thread: io.target.title.slice(0, 80), ...(step ? { step } : {}) },
        },
        // A bot's chat is not a thread page; its card has nothing to open.
        ...(botId ? {} : { target: { threadId, title: io.target.title.slice(0, 180) } }),
        rows: steps.map((label) => ({ label })),
        startedAtMs: started,
        ...(state === "running" ? {} : { endedAtMs: liveNow() }),
      },
    });
  };
  return new Promise<string | null>((resolve, reject) => {
    let done = false;
    let last = "";
    const finish = (reply: string | null | LiveFailure) => {
      if (done) return;
      done = true;
      clearTimeout(deadline);
      unsubscribe();
      io.signal.removeEventListener("abort", abort);
      if (reply instanceof LiveFailure) reject(reply);
      else resolve(reply || null);
    };
    const abort = () => finish(new LiveFailure("disconnected"));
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
      const steps = liveRunSteps(projection.turnItems, run.id);
      const say = (mode: "replace" | "final") => {
        if (!answer?.text.trim()) return;
        io.transcript({
          kind: "transcript",
          role: "assistant",
          itemId: replyId,
          mode,
          text: answer.text,
          sourceKind: "text",
          atMs: liveNow(),
        });
      };
      if (answer && answer.text !== last) {
        last = answer.text;
        // The projection repeats the whole answer so far: one utterance, replaced in place.
        say("replace");
      }
      switch (run.status) {
        case "queued":
        case "preparing":
        case "starting":
        case "running":
        case "waiting":
          card("running", steps);
          if (steps.length > 0 && !last) io.phase("working");
          return;
        case "completed":
          say("final");
          card("done", steps);
          return finish(answer?.text.trim() ?? null);
        default:
          // The thread stopped without an answer. The card says so and the call goes on.
          card("failed", steps);
          return finish(null);
      }
    };
    const unsubscribe = appAtomRegistry.subscribe(atom, read);
    io.signal.addEventListener("abort", abort, { once: true });
    read();
  });
}
