// @vitest-environment jsdom
import "./useMobileGoatBotSession.testHarness";
import { act } from "react";
import * as goatBot from "@goat2/client-runtime/goatBot";
import {
  EnvironmentId,
  OrchestrationV2TurnItemJson,
  type OrchestrationV2ProjectedTurnItem,
} from "@goat2/contracts";
import * as Schema from "effect/Schema";
import { afterEach, beforeEach, expect, it, vi } from "vite-plus/test";

import {
  bot,
  detailAtom,
  environment,
  harness,
  registry,
  render,
  setupSession,
  unmountSession,
  view,
} from "./useMobileGoatBotSession.testHarness";
import { conversation } from "./useMobileGoatBotSession.fixtures";
import * as botSessions from "./useMobileGoatBotSession";

// Counts timeline builds; each still runs the real builder.
vi.mock("@goat2/client-runtime/goatBot", async (original) => {
  const actual = await original<typeof import("@goat2/client-runtime/goatBot")>();
  return { ...actual, buildGoatBotTimeline: vi.fn(actual.buildGoatBotTimeline) };
});
const builds = vi.mocked(goatBot.buildGoatBotTimeline);

beforeEach(() => {
  setupSession();
  builds.mockClear();
});
afterEach(unmountSession);

type Row = OrchestrationV2ProjectedTurnItem;
const decodeItem = Schema.decodeUnknownSync(OrchestrationV2TurnItemJson);
const encodeItem = Schema.encodeSync(OrchestrationV2TurnItemJson);
const later = (seconds: number) =>
  new Date(Date.parse("2026-10-28T12:00:00.000Z") + seconds * 1000).toISOString();

/** The bot's reply (or a task's status line) as it streams in: only its text and updatedAt move. */
function streamed(from: Row, id: string, channel: object) {
  const source = encodeItem(from.item) as { readonly ordinal: number };
  let tick = 0;
  return (text: string, streaming = true): Row => {
    const item = decodeItem({
      ...source,
      id,
      messageId: `m-${id}`,
      ordinal: source.ordinal + 10,
      text,
      streaming,
      status: streaming ? "running" : "completed",
      updatedAt: later(++tick),
      channel,
    });
    return { ...from, position: from.position + 10, sourceItemId: item.id, item };
  };
}

const botText = (id: string) =>
  view.session.rows.flatMap((row) => (row.kind === "bot" && row.id === id ? [row.text] : []));

it("builds the timeline for a reply's first words and its end, never for its plain tokens", async () => {
  const env = EnvironmentId.make("env");
  harness.environments = [environment(env)];
  harness.botRef = bot(env);
  const [input, ack, card] = conversation({ environmentId: "env", threadId: "worker-1" });
  const meta = { conversationId: "conv-1", originKind: "goat" };
  const reply = streamed(ack!, "reply", { ...meta, kind: "receipt", inReplyToInputId: "in-1" });
  const items = [input!, ack!, card!];
  harness.items = [...items, reply("")];
  await render();
  expect(botText("reply")).toEqual([]);

  builds.mockClear();
  harness.items = [...items, reply("Look")];
  await render();
  expect(builds).toHaveBeenCalledTimes(1);
  expect(botText("reply")).toEqual(["Look"]);
  expect(view.session.streamingReplySources.get("reply")).toBe("bot");

  builds.mockClear();
  for (const text of ["Looking", "Looking at", "Looking at the", "Looking at the disks"]) {
    harness.items = [...items, reply(text)];
    await render();
  }
  expect(builds).toHaveBeenCalledTimes(0);
  // The row's own text is read live by its leaf; the timeline keeps the structure.
  expect(view.session.streamingReplyIds.has("reply")).toBe(true);

  harness.items = [...items, reply("Looking at the disks now.", false)];
  await render();
  expect(builds).toHaveBeenCalledTimes(1);
  expect(botText("reply")).toEqual(["Looking at the disks now."]);
  expect(view.session.streamingReplySources.has("reply")).toBe(false);
  await botSessions.disposeMobileGoatBotEnvironment(env);
});

it("follows each token of a task's streamed status line in the activity footer", async () => {
  const env = EnvironmentId.make("env");
  harness.environments = [environment(env)];
  harness.botRef = bot(env);
  harness.workerShell = { activityRunStatus: "preparing", pendingRuntimeRequest: null };
  const [input, ack, card] = conversation({ environmentId: "env", threadId: "worker-1" });
  const meta = { conversationId: "conv-1", originKind: "goat" };
  const status = streamed(ack!, "status", { ...meta, kind: "status", taskId: "task-1" });
  const items = [input!, ack!, card!];
  const texts: Array<string | undefined> = [];
  for (const text of ["Copy", "Copying disk", "Copying disk 2"]) {
    harness.items = [...items, status(text)];
    await render();
    texts.push(view.session.activity?.text);
  }
  expect(texts).toEqual(["Copy", "Copying disk", "Copying disk 2"]);
  await botSessions.disposeMobileGoatBotEnvironment(env);
});

it("keeps the timeline while a send is on its way and the shown thread moves per token", async () => {
  const env = EnvironmentId.make("goat2-pending");
  harness.environments = [environment(env)];
  harness.key.mockImplementation(() => "k-1");
  const receipt = Promise.withResolvers<void>();
  harness.run.mockImplementation(async (_registry, _command, args) => {
    if (!("input" in args) || !("idempotencyKey" in args.input))
      return { _tag: "Success", value: bot(env) };
    await receipt.promise;
    return { _tag: "Success", value: { inputId: "in-1", state: "accepted" } };
  });
  const unmountOtherScreen = registry.mount(detailAtom);
  try {
    await render();
    await act(async () => {
      expect(view.session.onSend("Check the disks")).toBe(true);
    });
    // The bot answers an earlier message while the new one has not reached the host yet.
    const [input, ack] = conversation({ environmentId: "env", threadId: "worker-1" });
    const reply = streamed(ack!, "reply", {
      conversationId: "conv-1",
      originKind: "goat",
      kind: "receipt",
      inReplyToInputId: "in-1",
    });
    const moveThread = () =>
      registry.set(detailAtom, {
        environmentId: env,
        projection: { runs: [], runtimeRequests: [], messages: {} },
      });
    harness.items = [input!, reply("On it")];
    await act(async () => moveThread());
    await render();
    expect(view.session.rows.some((row) => row.id === "pending:k-1")).toBe(true);
    expect(botText("reply")).toEqual(["On it"]);

    builds.mockClear();
    for (const text of ["On it,", "On it, checking", "On it, checking now"]) {
      harness.items = [input!, reply(text)];
      await act(async () => moveThread());
      await render();
    }
    expect(builds).toHaveBeenCalledTimes(0);
    expect(view.session.rows.some((row) => row.id === "pending:k-1")).toBe(true);
  } finally {
    unmountOtherScreen();
    await act(async () => {
      receipt.resolve();
      await receipt.promise;
    });
    await botSessions.disposeMobileGoatBotEnvironment(env);
  }
});

it("keeps streamingReplySources and rows quiet while a streaming reply is still a NO_REPLY prefix, and releases on divergence", async () => {
  const env = EnvironmentId.make("env-nr");
  harness.environments = [environment(env)];
  harness.botRef = bot(env);
  const [input, ack, card] = conversation({ environmentId: "env-nr", threadId: "worker-1" });
  const meta = { conversationId: "conv-1", originKind: "goat" };
  const reply = streamed(ack!, "reply", { ...meta, kind: "receipt", inReplyToInputId: "in-1" });
  const items = [input!, ack!, card!];

  harness.items = [...items, reply("NO")];
  await render();
  expect(botText("reply")).toEqual([]);
  expect(view.session.streamingReplySources.has("reply")).toBe(false);
  expect(view.session.streamingReplyIds.has("reply")).toBe(false);

  harness.items = [...items, reply("NO_REPLY")];
  await render();
  expect(botText("reply")).toEqual([]);
  expect(view.session.streamingReplySources.has("reply")).toBe(false);

  harness.items = [...items, reply("NO_PROBLEM, checking now")];
  await render();
  expect(botText("reply")).toEqual(["NO_PROBLEM, checking now"]);
  expect(view.session.streamingReplySources.get("reply")).toBe("bot");
  await botSessions.disposeMobileGoatBotEnvironment(env);
});

