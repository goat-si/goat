import { assert, it } from "@effect/vitest";
import * as IdAllocator from "@goat/provider-core/server/IdAllocator";
import * as McpProviderSessions from "@goat/provider-core/server/McpProviderSessions";
import * as Effect from "effect/Effect";
import { TestClock } from "effect/testing";
import { CODEX_DRIVER_KIND } from "./CodexAdapterV2.ts";
import { fixture, layerAdapterTest } from "./CodexAdapterV2.attachment.testkit.ts";
import { makeCodexReplayTurn } from "./CodexReplay.testkit.ts";

it.effect("stops an approved command whose process ID arrives after the native turn ends", () =>
  Effect.scoped(
    Effect.gen(function* () {
      const f = fixture("approved-shell");
      const threadId = f.nativeThreadId;
      const turnId = "turn-1";
      yield* (yield* McpProviderSessions.McpProviderSessions).set(f.config);
      f.start();
      yield* f.turnStart(3, 1, false);
      const item = {
        id: "awaiting-approval",
        type: "commandExecution",
        source: "agent",
        command: "sleep 60",
        cwd: "/workspace",
        processId: null,
        status: "inProgress",
        commandActions: [],
        aggregatedOutput: null,
        durationMs: null,
        exitCode: null,
      };
      f.entries.push(
        {
          type: "emit_inbound",
          frame: {
            method: "item/started",
            params: { threadId, turnId, item, startedAtMs: 1782622440500 },
          },
        },
        {
          type: "expect_outbound",
          frame: { id: 4, method: "thread/backgroundTerminals/list", params: { threadId } },
        },
        {
          type: "emit_inbound",
          frame: {
            id: 4,
            result: {
              data: [
                { itemId: "another-turn", processId: "leave-alone" },
                { itemId: item.id, processId: "target" },
              ],
              nextCursor: null,
            },
          },
        },
        {
          type: "expect_outbound",
          frame: { id: 5, method: "turn/interrupt", params: { threadId, turnId } },
        },
        { type: "emit_inbound", frame: { id: 5, result: {} } },
        {
          type: "emit_inbound",
          frame: {
            method: "turn/completed",
            params: { threadId, turn: makeCodexReplayTurn({ id: turnId, status: "interrupted" }) },
          },
        },
        {
          type: "expect_outbound",
          frame: {
            id: 6,
            method: "thread/backgroundTerminals/terminate",
            params: { threadId, processId: "target" },
          },
        },
        { type: "emit_inbound", frame: { id: 6, result: { terminated: true } } },
      );
      const replay = yield* f.open;
      yield* replay.startTurn(1);
      yield* TestClock.adjust(1);
      assert.isTrue(
        [...replay.nodeStatuses].some(
          ([id, states]) => id.includes(item.id) && states.includes("running"),
        ),
      );
      const allocator = yield* IdAllocator.IdAllocatorV2;
      yield* replay.runtime.interruptTurn({
        providerThread: replay.providerThread,
        providerTurnId: allocator.derive.providerTurn({
          driver: CODEX_DRIVER_KIND,
          nativeTurnId: turnId,
        }),
      });
      assert.deepEqual(
        replay.requests.filter((method) => method.startsWith("thread/backgroundTerminals/")),
        ["thread/backgroundTerminals/list", "thread/backgroundTerminals/terminate"],
      );
    }),
  ).pipe(Effect.provide(layerAdapterTest)),
);
