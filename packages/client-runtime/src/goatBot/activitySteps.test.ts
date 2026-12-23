import {
  EnvironmentId,
  OrchestrationV2TurnItemJson,
  ThreadId,
  type OrchestrationV2ProjectedTurnItem,
  type ScopedThreadRef,
} from "@goat2/contracts";
import * as Schema from "effect/Schema";
import { Atom, AtomRegistry } from "effect/reactivity";
import { describe, expect, it } from "vite-plus/test";

import { EMPTY_THREAD_HISTORY_META, type ThreadHistoryMeta } from "../state/threadHistoryMerge.ts";
import { createGoatBotActivityStepsAtoms, goatBotActivitySources } from "./activitySteps.ts";

const decode = Schema.decodeUnknownSync(OrchestrationV2TurnItemJson);
const env = EnvironmentId.make("env");
const sessionA = "goat-bot-session:a";
const sessionB = "goat-bot-session:b";
const sessionC = "goat-bot-session:c";
const at = (second: number) => `2026-11-12T03:00:${String(second).padStart(2, "0")}.000Z`;

function projected(json: object): OrchestrationV2ProjectedTurnItem {
  const item = decode(json);
  return {
    position: 0,
    visibility: "local",
    sourceThreadId: item.threadId,
    sourceItemId: item.id,
    item,
  };
}

const base = (threadId: string, id: string, second: number, status = "completed") => ({
  id,
  threadId,
  runId: threadId === "bot" ? null : "run-1",
  nodeId: null,
  providerThreadId: null,
  providerTurnId: null,
  nativeItemRef: null,
  parentItemId: null,
  ordinal: 0,
  status,
  title: null,
  startedAt: at(second),
  completedAt: at(second),
  updatedAt: at(second),
});
const meta = { conversationId: "conv-1", originKind: "goat" };

// The bot conversation: the person's messages, GOAT Bot's replies and the hidden turn chips.
const said = (id: string, second: number) =>
  projected({
    ...base("bot", id, second),
    type: "user_message",
    messageId: "m-" + id,
    inputIntent: "turn_start",
    text: "Message " + id,
    attachments: [],
    createdBy: "user",
    creationSource: "web",
    channel: { ...meta, kind: "inbound", inputId: "in-" + id, readAt: at(second) },
  });
function chip(
  id: string,
  second: number,
  worker: object,
  fields: {
    status?: string;
    version?: number;
    kind?: string;
    taskId?: string;
    createdAt?: number;
    generation?: number;
  } = {},
) {
  return projected({
    ...base("bot", id, second),
    type: "notification",
    source: { kind: "background_task" },
    outcome: "updated",
    summary: "Work updated",
    ledgerTask: {
      taskId: fields.taskId ?? "task-" + id,
      kind: fields.kind ?? "turn",
      conversationId: "conv-1",
      taskVersion: fields.version ?? 1,
      title: "Turn " + id,
      status: fields.status ?? "completed",
      originKind: "goat",
      requesterLabel: "Jun",
      createdAt: at(fields.createdAt ?? second),
      updatedAt: at(second),
      worker,
      openQuestionCount: 0,
      ...(fields.generation === undefined ? {} : { generation: fields.generation }),
    },
  });
}
const local = (threadId: string, runId = "run-1") => ({ environmentId: "env", threadId, runId });

// Steps on a session or worker thread.
const ran = (
  id: string,
  second: number,
  actions: object[] = [],
  extra: object = {},
  thread = sessionA,
) =>
  projected({
    ...base(thread, id, second),
    type: "command_execution",
    input: actions.length > 0 ? "cat " + id : "vp test " + id,
    commandActions: actions,
    exitCode: 0,
    ...extra,
  });
const thought = (id: string, second: number, extra: object = {}) =>
  projected({
    ...base(sessionA, id, second),
    type: "reasoning",
    text: "Hmm",
    streaming: false,
    ...extra,
  });

function sourcesOf(
  botItems: ReadonlyArray<OrchestrationV2ProjectedTurnItem>,
  taskId: string | null = null,
) {
  return goatBotActivitySources({
    visibleTurnItems: botItems,
    botEnvironmentId: env,
    taskId,
    boundedSnapshots: true,
  });
}

const turn = (taskId: string, second: number, running = false) => ({
  taskId,
  since: at(second),
  running,
});

describe("goatBotActivityPlacement", () => {
  it("reads nothing from a server that sends a thread's whole history", () => {
    const botItems = [
      said("u1", 0),
      chip("c1", 1, local(sessionA)),
      chip("c2", 2, { environmentId: "env", threadId: sessionB, host: "mac-studio" }),
    ];
    const task = [
      chip(
        "t1",
        1,
        { environmentId: "env", threadId: "worker-1" },
        { kind: "work", taskId: "task-1" },
      ),
    ];
    const whole = (items: typeof botItems, taskId: string | null) =>
      goatBotActivitySources({
        visibleTurnItems: items,
        botEnvironmentId: env,
        taskId,
        boundedSnapshots: false,
      });
    expect(whole(botItems, null)).toEqual([
      { kind: "elsewhere", host: "mac-studio", at: at(2), turn: turn("task-c2", 2) },
    ]);
    expect(whole(task, "task-1")).toEqual([]);
  });

  it("ranks sessions by when their turn started, not when its chip last changed", () => {
    const botItems = [
      chip("c0", 1, local(sessionC)),
      chip("c1", 10, local(sessionA)),
      chip("c2", 20, local(sessionB)),
      // The oldest turn's chip changes last; it stays the oldest.
      chip("c0v2", 30, local(sessionC), { version: 2, taskId: "task-c0", createdAt: 1 }),
    ];
    const local0 = sourcesOf(botItems)[0];
    expect(local0?.kind === "local" ? local0.refs.map((ref) => ref.threadId) : null).toEqual([
      sessionB,
    ]);
  });

});

describe("createGoatBotActivityStepsAtoms", () => {
  it("keeps the same steps while only assistant or reasoning text streams", () => {
    const items = Atom.make<ReadonlyArray<OrchestrationV2ProjectedTurnItem>>([]);
    const history = Atom.make<ThreadHistoryMeta>(EMPTY_THREAD_HISTORY_META);
    const atoms = createGoatBotActivityStepsAtoms({
      quietVisibleTurnItemsAtom: () => items,
      historyAtom: () => history,
    });
    const registry = AtomRegistry.make();
    const ref: ScopedThreadRef = { environmentId: env, threadId: ThreadId.make(sessionA) };
    const stepsAtom = atoms.stepsAtom(ref);
    const unmount = registry.mount(stepsAtom);
    const running = ran("x", 2, [], { status: "running", output: "a" });
    registry.set(items, [thought("t", 1), running]);
    const first = registry.get(stepsAtom);
    expect(first.steps.map((step) => step.id)).toEqual(["x"]);

    // New reasoning, a reply and more output from the same running command change no step.
    registry.set(items, [
      thought("t", 1),
      thought("t2", 2),
      ran("x", 2, [], { status: "running", output: "a\nb" }),
      projected({
        ...base(sessionA, "m", 3),
        type: "assistant_message",
        messageId: "m",
        text: "Hi",
        streaming: true,
      }),
    ]);
    expect(registry.get(stepsAtom)).toBe(first);

    registry.set(items, [thought("t", 1), ran("x", 2)]);
    const finished = registry.get(stepsAtom);
    expect(finished).not.toBe(first);
    expect(finished.steps.map((step) => step.state)).toEqual(["done"]);
    unmount();
  });

  it("lets go of the source thread once the last reader unmounts", () => {
    let reading = 0;
    const items = Atom.make<ReadonlyArray<OrchestrationV2ProjectedTurnItem>>([]);
    // Stands for the thread's live subscription: it runs only while something reads it.
    const subscription = Atom.make((get) => {
      reading += 1;
      get.addFinalizer(() => {
        reading -= 1;
      });
      return get(items);
    });
    const history = Atom.make<ThreadHistoryMeta>(EMPTY_THREAD_HISTORY_META);
    const atoms = createGoatBotActivityStepsAtoms({
      quietVisibleTurnItemsAtom: () => subscription,
      historyAtom: () => history,
    });
    const tasks: Array<() => void> = [];
    const registry = AtomRegistry.make({
      scheduleTask: (task) => {
        tasks.push(task);
        return () => {};
      },
    });
    const settle = () => {
      for (const task of tasks.splice(0)) task();
    };
    const ref: ScopedThreadRef = { environmentId: env, threadId: ThreadId.make(sessionA) };
    const first = registry.mount(atoms.stepsAtom(ref));
    const second = registry.mount(atoms.stepsAtom(ref));
    expect(reading).toBe(1);
    first();
    settle();
    expect(reading).toBe(1);
    second();
    settle();
    expect(reading).toBe(0);
  });
});
