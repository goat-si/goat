// @vitest-environment jsdom
import "./useMobileGoatBotSession.testHarness";
import { act } from "react";
import { recordGoat2ProjectionClientRequestIds } from "@goat/client-runtime/goat2/thread-confirmation";
import { EnvironmentId, OrchestrationV2TurnItemJson, type OrchestrationV2ProjectedTurnItem } from "@goat/contracts";
import * as Schema from "effect/Schema";
import { afterEach, beforeEach, expect, it } from "vite-plus/test";

import {
  bot,
  environment,
  harness,
  render,
  setupSession,
  unmountSession,
  view,
} from "./useMobileGoatBotSession.testHarness";
import * as botSessions from "./useMobileGoatBotSession";

beforeEach(setupSession);
afterEach(unmountSession);

const decodeItem = Schema.decodeUnknownSync(OrchestrationV2TurnItemJson);
const at = "2026-12-05T08:00:00.000Z";

/** A GOAT 2 host's projected person message: no channel metadata, messageId = the host input id. */
function hostMessage(inputId: string, text: string, ordinal: number): OrchestrationV2ProjectedTurnItem {
  const item = decodeItem({
    id: inputId,
    threadId: "bot",
    runId: inputId,
    nodeId: null,
    providerThreadId: null,
    providerTurnId: null,
    nativeItemRef: null,
    parentItemId: null,
    ordinal,
    status: "completed",
    title: null,
    startedAt: at,
    completedAt: at,
    updatedAt: at,
    type: "user_message",
    messageId: inputId,
    inputIntent: "turn_start",
    text,
    attachments: [],
    createdBy: "user",
    creationSource: "web",
  });
  return { position: ordinal, visibility: "synthetic", sourceThreadId: item.threadId, sourceItemId: item.id, item };
}

const userRows = () =>
  view.session.rows.flatMap((row) => (row.kind === "user" ? [{ id: row.id, text: row.text }] : []));

it("on a GOAT 2 host each sent message shows once, in order, before and after its receipt", async () => {
  const env = EnvironmentId.make("goat2-dedup");
  harness.environments = [environment(env)];
  let key = 0;
  harness.key.mockImplementation(() => `k-${++key}`);
  const receipts = new Map<string, PromiseWithResolvers<void>>();
  harness.run.mockImplementation(async (_registry, _command, args) => {
    if (!("input" in args) || !("idempotencyKey" in args.input))
      return { _tag: "Success", value: bot(env) };
    const idempotencyKey = args.input.idempotencyKey as string;
    await receipts.get(idempotencyKey)?.promise;
    return { _tag: "Success", value: { inputId: `in-${idempotencyKey.slice(2)}`, state: "accepted" } };
  });
  await render();
  expect(view.session.canSend).toBe(true);

  // First message: the receipt arrives, then the host's row.
  await act(async () => {
    expect(view.session.onSend("ㅎㅇㅎㅇ")).toBe(true);
  });
  harness.items = [hostMessage("in-1", "ㅎㅇㅎㅇ", 0)];
  recordGoat2ProjectionClientRequestIds({}, null, new Set(["k-1"]), { environmentId: env, threadId: "bot" });
  await render();
  expect(userRows()).toEqual([{ id: "in-1", text: "ㅎㅇㅎㅇ" }]);

  // Second message: the host's row arrives while the receipt is still on its way.
  const late = Promise.withResolvers<void>();
  receipts.set("k-2", late);
  await act(async () => {
    expect(view.session.onSend("안녕")).toBe(true);
  });
  harness.items = [hostMessage("in-1", "ㅎㅇㅎㅇ", 0), hostMessage("in-2", "안녕", 1)];
  recordGoat2ProjectionClientRequestIds({}, null, new Set(["k-1", "k-2"]), { environmentId: env, threadId: "bot" });
  await render();
  expect(userRows()).toEqual([
    { id: "in-1", text: "ㅎㅇㅎㅇ" },
    { id: "in-2", text: "안녕" },
  ]);
  await act(async () => {
    late.resolve();
    await late.promise;
  });
  await render();
  expect(userRows()).toEqual([
    { id: "in-1", text: "ㅎㅇㅎㅇ" },
    { id: "in-2", text: "안녕" },
  ]);
  expect(view.session.rows.filter((row) => row.id.startsWith("pending:"))).toEqual([]);
  await botSessions.disposeMobileGoatBotEnvironment(env);
});

