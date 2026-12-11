import "./goatBotScreenTestHarness";
// The chat switcher (#4246) reads chat titles from the thread store.
vi.mock("../../state/entities", () => ({ useThreadShell: () => null }));
import { RegistryContext } from "@effect/atom-react";
import {
  buildGoatBotTimeline,
  goatBotActivityPlacement,
  goatBotActivityRowTurns,
  goatBotActivitySources,
  goatBotItemReaders,
  goatBotSourceSteps,
  type GoatBotRow,
} from "@goat2/client-runtime/goatBot";
import {
  type BotProfile,
  ChannelTaskId,
  EnvironmentId,
  OrchestrationV2TurnItemJson,
  type OrchestrationV2ProjectedTurnItem,
} from "@goat2/contracts";
import { AtomRegistry } from "effect/reactivity";
import * as Schema from "effect/Schema";
import { act, type ReactNode } from "react";
import { expect, it, vi } from "vite-plus/test";

vi.mock("./useGoatBotSettingsSheet", () => ({ useGoatBotSettingsSheet: () => undefined }));

import { chatFiles, list, render, screenSession, threadReads } from "./goatBotScreenTestHarness";
import { GoatBotScreen } from "./GoatBotScreen";
// Loads the thread-state stand-in, so its fixture atoms exist before any reader asks.
import "../../state/threads";

// Stored-shape items, as the server keeps them: the bot conversation and a session's steps.
const decode = Schema.decodeUnknownSync(OrchestrationV2TurnItemJson);
const at = (second: number) => `2026-11-12T03:00:${String(second).padStart(2, "0")}.000Z`;
const SESSION = "goat-bot-session:a";
const WORKER = "channel-worker:t1";
const projected = (json: object): OrchestrationV2ProjectedTurnItem => {
  const item = decode(json);
  return {
    position: 0,
    visibility: "local",
    sourceThreadId: item.threadId,
    sourceItemId: item.id,
    item,
  };
};
const base = (threadId: string, id: string, second: number, extra: object = {}) => ({
  id,
  threadId,
  runId: threadId === "bot" ? null : "run-1",
  nodeId: null,
  providerThreadId: null,
  providerTurnId: null,
  nativeItemRef: null,
  parentItemId: null,
  ordinal: 0,
  status: "completed",
  title: null,
  startedAt: at(second),
  completedAt: at(second),
  updatedAt: at(second),
  ...extra,
});
const meta = { conversationId: "conv-1", originKind: "goat" };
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
const replied = (id: string, second: number, taskId: string, taskGeneration?: number) =>
  projected({
    ...base("bot", id, second),
    type: "assistant_message",
    messageId: "m-" + id,
    text: "Reply " + id,
    streaming: false,
    channel: {
      ...meta,
      kind: "result",
      taskId,
      ...(taskGeneration === undefined ? {} : { taskGeneration }),
    },
  });
const chip = (
  taskId: string,
  second: number,
  worker: object,
  fields: { status?: string; kind?: string; createdAt?: number; generation?: number } = {},
) =>
  projected({
    ...base("bot", "chip-" + taskId + "-" + second, second),
    type: "notification",
    source: { kind: "background_task" },
    outcome: "updated",
    summary: "Work updated",
    ledgerTask: {
      taskId,
      kind: fields.kind ?? "turn",
      conversationId: "conv-1",
      taskVersion: second,
      title: "Work " + taskId,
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
const here = (threadId: string) => ({ environmentId: "env", threadId, runId: "run-1" });
const ran = (id: string, second: number, thread = SESSION, extra: object = {}) =>
  projected({
    ...base(thread, id, second, extra),
    type: "command_execution",
    input: "vp test " + id,
    commandActions: [],
    exitCode: 0,
  });
const read = (id: string, second: number, thread = SESSION) =>
  projected({
    ...base(thread, id, second),
    type: "command_execution",
    input: "cat " + id,
    commandActions: [{ type: "read", path: id + ".ts" }],
    exitCode: 0,
  });

let registry = AtomRegistry.make();
function setup() {
  registry = AtomRegistry.make();
  Object.assign(screenSession, {
    rows: [],
    visibleTurnItems: [],
    boundedSnapshots: true,
    environmentId: "env",
    threadId: "bot",
    supportsTaskThreads: false,
    activity: null,
  });
  list.unmounted.clear();
  chatFiles.cardMounts = 0;
  threadReads.held.length = 0;
  threadReads.released.length = 0;
}
function rowsOf(items: ReadonlyArray<OrchestrationV2ProjectedTurnItem>, taskId?: string) {
  return buildGoatBotTimeline({
    visibleTurnItems: items,
    pendingInputs: [],
    readers: goatBotItemReaders,
    ...(taskId === undefined ? {} : { taskId }),
    conversationOnly: screenSession.supportsTaskThreads,
    answerReferences: true,
  });
}
/** The conversation as the session derives it, rows and items together. */
function conversation(items: ReadonlyArray<OrchestrationV2ProjectedTurnItem>, taskId?: string) {
  screenSession.visibleTurnItems = items;
  screenSession.rows = rowsOf(items, taskId) as GoatBotRow[];
}
const steps = (thread: string, items: ReadonlyArray<OrchestrationV2ProjectedTurnItem>) =>
  act(() => registry.set(threadReads.itemsAtom!("env\u0000" + thread), items));
const key = (thread: string) => "env\u0000" + thread;
async function mount(element: ReactNode) {
  const view = await render(
    <RegistryContext.Provider value={registry}>{element}</RegistryContext.Provider>,
  );
  return {
    ...view,
    rerender: (next: ReactNode) =>
      view.rerender(<RegistryContext.Provider value={registry}>{next}</RegistryContext.Provider>),
  };
}
const line = (container: HTMLElement) =>
  container.querySelector<HTMLButtonElement>("button[data-hint]");
const press = (button: HTMLButtonElement | null) => act(async () => button?.click());
const cell = (container: HTMLElement, rowId: string) =>
  container.querySelector(`[data-row="${rowId}"]`);

const answered = [said("u1", 0), chip("c1", 1, here(SESSION)), replied("r1", 20, "c1")];
const work = [read("a", 3), ran("c1", 5), ran("c2", 6)];
const scout = {
  botId: "scout",
  name: "Scout",
  role: "member",
  environmentId: "env",
  sessionThreadId: "scout-thread",
  state: "active",
  avatar: null,
  purpose: "",
  defaultModelSelection: null,
} as unknown as BotProfile;

// A task's own view: the work it started, its worker's steps, and the reply they led to.
const TASK = ChannelTaskId.make("t1");
const worker = { environmentId: "env", threadId: WORKER };
const taskItems = [
  said("u1", 0),
  replied("r-start", 2, "t1", 2),
  chip("t1", 6, worker, { kind: "work", status: "running", createdAt: 1, generation: 2 }),
  replied("r2", 20, "t1", 2),
];
const workerWork = [read("a", 3, WORKER), ran("c1", 5, WORKER), ran("c2", 6, WORKER)];
function taskView() {
  screenSession.supportsTaskThreads = true;
  conversation(taskItems, "t1");
}

it("keeps the main chat free of steps lines and reads no session, for the main bot and a member (D3)", async () => {
  setup();
  conversation([
    ...answered,
    said("u2", 30),
    chip("c2", 31, { environmentId: "other", threadId: "goat-bot-session:x", host: "laptop" }),
    replied("r2", 40, "c2"),
  ]);
  screenSession.activity = { state: "working", text: "Working" };
  await steps(SESSION, work);
  for (const member of [undefined, scout]) {
    const view = await mount(<GoatBotScreen visible member={member} />);
    try {
      expect(line(view.container)).toBeNull();
      expect(view.container.textContent).not.toContain("Read 1 file");
      expect(view.container.textContent).not.toContain("Steps ran on");
      expect(threadReads.held).toEqual([]);
      // The live progress line stays: it says the bot is at work, not what each step did.
      expect(
        view.container.querySelector('[data-testid="goat-bot-progress-line"]')?.textContent,
      ).toContain("Working");
    } finally {
      await view.unmount();
    }
  }
});

it("shows no live progress line while the bot's computer is offline (kept activity is never live)", async () => {
  setup();
  conversation(answered);
  screenSession.activity = { state: "working", text: "Working" };
  screenSession.homeConnected = false;
  const view = await mount(<GoatBotScreen visible />);
  try {
    expect(view.container.querySelector('[data-testid="goat-bot-progress-line"]')).toBeNull();
  } finally {
    screenSession.homeConnected = true;
    await view.unmount();
  }
});

it("in a task's view, shows the conversation only: no steps line above a reply and no worker steps read (owner 2026-12-10)", async () => {
  setup();
  taskView();
  await steps(WORKER, workerWork);
  const view = await mount(<GoatBotScreen visible taskId={TASK} />);
  try {
    // The task's steps open in its Peek from Home; the chat keeps the replies.
    expect(line(view.container)).toBeNull();
    expect(view.container.textContent).not.toContain("Read 1 file");
    expect(view.container.textContent).not.toContain("vp test c2");
    expect(cell(view.container, "r2")).not.toBeNull();
    expect(threadReads.held).not.toContain(key(WORKER));
  } finally {
    await view.unmount();
  }
});

vi.mock("./GoatBotHeroFace", () => ({ GoatBotHeroFace: () => null }));
