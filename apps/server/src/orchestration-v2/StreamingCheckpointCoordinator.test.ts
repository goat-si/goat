import { describe, expect, it } from "@effect/vitest";
import { PlanId, type OrchestrationV2TurnItem } from "@goat/contracts";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Option from "effect/Option";
import * as TestClock from "effect/testing/TestClock";
import {
  isCoalescibleItemUpdate,
  makeStreamingCheckpointCoordinator,
} from "./StreamingCheckpointCoordinator.ts";

const item = {
  type: "assistant_message",
  id: "item:1",
  threadId: "thread:1",
  runId: "run:1",
  nodeId: null,
  providerThreadId: null,
  providerTurnId: null,
  nativeItemRef: null,
  parentItemId: null,
  ordinal: 1,
  status: "running",
  title: null,
  startedAt: null,
  completedAt: null,
  updatedAt: "2026-01-01T00:00:00Z",
  messageId: "message:1",
  text: "first",
  textOmitted: false,
  streaming: true,
} as unknown as Extract<OrchestrationV2TurnItem, { type: "assistant_message" }>;

describe("streaming checkpoint classification", () => {
  it("only coalesces streaming content and timestamp changes on an established item", () => {
    expect(isCoalescibleItemUpdate(undefined, item)).toBe(false);
    expect(isCoalescibleItemUpdate(item, { ...item, text: "second" })).toBe(true);
    expect(
      isCoalescibleItemUpdate(item, {
        ...item,
        updatedAt: "2026-01-01T00:00:01Z" as unknown as typeof item.updatedAt,
      }),
    ).toBe(true);
    expect(isCoalescibleItemUpdate(item, { ...item, ordinal: 2, text: "second" })).toBe(false);
    expect(isCoalescibleItemUpdate(item, { ...item, phase: "final_answer" })).toBe(false);
    expect(isCoalescibleItemUpdate(item, { ...item, delivery: "async" })).toBe(false);
    expect(isCoalescibleItemUpdate(item, { ...item, attachments: [] })).toBe(false);
    expect(isCoalescibleItemUpdate(item, { ...item, status: "completed" })).toBe(false);
    expect(isCoalescibleItemUpdate(item, { ...item, streaming: false })).toBe(false);
    expect(isCoalescibleItemUpdate({ ...item, streaming: false }, item)).toBe(false);
  });

  it("coalesces reasoning and plan content but persists other item kinds", () => {
    const reasoning = { ...item, type: "reasoning" as const, text: "think" };
    const plan = {
      ...item,
      type: "proposed_plan" as const,
      planId: PlanId.make("plan:1"),
      markdown: "plan",
    };
    expect(isCoalescibleItemUpdate(reasoning, { ...reasoning, text: "thinking" })).toBe(true);
    expect(isCoalescibleItemUpdate(plan, { ...plan, markdown: "new plan" })).toBe(true);
    const command = { ...item, type: "command_execution" } as unknown as OrchestrationV2TurnItem;
    expect(isCoalescibleItemUpdate(command, command)).toBe(false);
  });
});

it.effect("persists only the latest pending entity after two seconds", () =>
  Effect.gen(function* () {
    const written: string[] = [];
    const failed = yield* Deferred.make<void, never>();
    const coordinator = yield* makeStreamingCheckpointCoordinator((value: string) =>
      Effect.sync(() => {
        written.push(value);
      }),
    );
    yield* coordinator.offer({ key: "one", value: "a", bytes: 1, failed });
    yield* coordinator.offer({ key: "one", value: "ab", bytes: 2, failed });
    yield* TestClock.adjust("1 second");
    expect(written).toEqual([]);
    yield* TestClock.adjust("1 second");
    expect(written).toEqual(["ab"]);
  }),
);

it.effect("reports a timed checkpoint failure to its provider stream", () =>
  Effect.gen(function* () {
    const failed = yield* Deferred.make<void, string>();
    const coordinator = yield* makeStreamingCheckpointCoordinator((_value: string) =>
      Effect.fail("disk full"),
    );
    yield* coordinator.offer({ key: "one", value: "a", bytes: 1, failed });
    yield* TestClock.adjust("2 seconds");
    expect(yield* Effect.flip(Deferred.await(failed))).toBe("disk full");
  }),
);

it.effect("flushes pending updates in their latest causal order before a boundary", () =>
  Effect.gen(function* () {
    const written: string[] = [];
    const failed = yield* Deferred.make<void, never>();
    const coordinator = yield* makeStreamingCheckpointCoordinator((value: string) =>
      Effect.sync(() => {
        written.push(value);
      }),
    );
    yield* coordinator.offer({ key: "one", value: "a", bytes: 1, failed });
    yield* coordinator.offer({ key: "two", value: "b", bytes: 1, failed });
    yield* coordinator.offer({ key: "one", value: "c", bytes: 1, failed });
    yield* coordinator.flush;
    expect(written).toEqual(["b", "c"]);
  }),
);

it.effect("a provider boundary flushes its own stream without flushing another", () =>
  Effect.gen(function* () {
    const written: string[] = [];
    const first = yield* Deferred.make<void, never>();
    const second = yield* Deferred.make<void, never>();
    const coordinator = yield* makeStreamingCheckpointCoordinator((value: string) =>
      Effect.sync(() => {
        written.push(value);
      }),
    );
    yield* coordinator.offer({ key: "one", value: "a", bytes: 1, failed: first });
    yield* coordinator.offer({ key: "two", value: "b", bytes: 1, failed: second });
    yield* coordinator.flushOwner(first);
    expect(written).toEqual(["a"]);
    yield* TestClock.adjust("2 seconds");
    expect(written).toEqual(["a", "b"]);
  }),
);

it.effect("flushes on entity capacity and bypasses an oversized payload", () =>
  Effect.gen(function* () {
    let writes = 0;
    const failed = yield* Deferred.make<void, never>();
    const coordinator = yield* makeStreamingCheckpointCoordinator((_value: number) =>
      Effect.sync(() => {
        writes++;
      }),
    );
    for (let index = 0; index < 1025; index++) {
      expect(yield* coordinator.offer({ key: String(index), value: index, bytes: 1, failed })).toBe(
        true,
      );
    }
    expect(writes).toBe(1024);
    expect(
      yield* coordinator.offer({ key: "large", value: 0, bytes: 16 * 1024 * 1024 + 1, failed }),
    ).toBe(false);
    yield* coordinator.close;
    expect(writes).toBe(1025);
  }),
);

it.effect("shutdown drains other pending streams after a checkpoint write fails", () =>
  Effect.gen(function* () {
    const written: string[] = [];
    const first = yield* Deferred.make<void, string>();
    const second = yield* Deferred.make<void, string>();
    const coordinator = yield* makeStreamingCheckpointCoordinator((value: string) =>
      value === "bad"
        ? Effect.fail("disk full")
        : Effect.sync(() => {
            written.push(value);
          }),
    );
    yield* coordinator.offer({ key: "one", value: "bad", bytes: 1, failed: first });
    yield* coordinator.offer({ key: "two", value: "good", bytes: 1, failed: second });
    expect(yield* Effect.flip(coordinator.close)).toBe("disk full");
    expect(yield* Effect.flip(Deferred.await(first))).toBe("disk full");
    expect(written).toEqual(["good"]);
  }),
);

it.effect("a failing boundary drains the rest of its provider stream", () =>
  Effect.gen(function* () {
    const written: string[] = [];
    const failed = yield* Deferred.make<void, string>();
    const coordinator = yield* makeStreamingCheckpointCoordinator((value: string) =>
      value === "bad"
        ? Effect.fail("disk full")
        : Effect.sync(() => {
            written.push(value);
          }),
    );
    yield* coordinator.offer({ key: "one", value: "bad", bytes: 1, failed });
    yield* coordinator.offer({ key: "two", value: "good", bytes: 1, failed });
    expect(yield* Effect.flip(coordinator.flushOwner(failed))).toBe("disk full");
    expect(written).toEqual(["good"]);
  }),
);

it.effect("capacity pressure reports a failed write only to its originating stream", () =>
  Effect.gen(function* () {
    const written: string[] = [];
    const original = yield* Deferred.make<void, string>();
    const admitting = yield* Deferred.make<void, string>();
    const coordinator = yield* makeStreamingCheckpointCoordinator((value: string) =>
      value === "bad"
        ? Effect.fail("disk full")
        : Effect.sync(() => {
            written.push(value);
          }),
    );
    yield* coordinator.offer({ key: "bad", value: "bad", bytes: 1, failed: original });
    for (let index = 0; index < 1023; index++)
      yield* coordinator.offer({
        key: `old-${index}`,
        value: `old-${index}`,
        bytes: 1,
        failed: original,
      });
    expect(
      yield* coordinator.offer({ key: "new", value: "new", bytes: 1, failed: admitting }),
    ).toBe(true);
    expect(yield* Effect.flip(Deferred.await(original))).toBe("disk full");
    expect(Option.isNone(yield* Deferred.poll(admitting))).toBe(true);
    yield* coordinator.flushOwner(admitting);
    expect(written).toHaveLength(1024);
    expect(written.at(-1)).toBe("new");
  }),
);

it.effect("replacing a key owned by another stream reports a write failure to that owner", () =>
  Effect.gen(function* () {
    const written: string[] = [];
    const original = yield* Deferred.make<void, string>();
    const admitting = yield* Deferred.make<void, string>();
    const coordinator = yield* makeStreamingCheckpointCoordinator((value: string) =>
      value === "bad"
        ? Effect.fail("disk full")
        : Effect.sync(() => {
            written.push(value);
          }),
    );
    yield* coordinator.offer({ key: "same", value: "bad", bytes: 1, failed: original });
    expect(
      yield* coordinator.offer({ key: "same", value: "new", bytes: 1, failed: admitting }),
    ).toBe(true);
    expect(yield* Effect.flip(Deferred.await(original))).toBe("disk full");
    expect(Option.isNone(yield* Deferred.poll(admitting))).toBe(true);
    yield* coordinator.flushOwner(admitting);
    expect(written).toEqual(["new"]);
  }),
);

it.effect("capacity pressure still fails the admitting stream when its own write fails", () =>
  Effect.gen(function* () {
    const failed = yield* Deferred.make<void, string>();
    const coordinator = yield* makeStreamingCheckpointCoordinator((_value: string) =>
      Effect.fail("disk full"),
    );
    yield* coordinator.offer({ key: "bad", value: "bad", bytes: 16 * 1024 * 1024, failed });
    expect(
      yield* Effect.flip(coordinator.offer({ key: "new", value: "new", bytes: 1, failed })),
    ).toBe("disk full");
    expect(yield* Effect.flip(Deferred.await(failed))).toBe("disk full");
  }),
);

it.effect("an interrupted admission retains a published checkpoint", () =>
  Effect.gen(function* () {
    const published = yield* Deferred.make<void>();
    const release = yield* Deferred.make<void>();
    const failed = yield* Deferred.make<void, never>();
    const written: string[] = [];
    const coordinator = yield* makeStreamingCheckpointCoordinator((value: string) =>
      Effect.sync(() => {
        written.push(value);
      }),
    );
    const admission = yield* coordinator
      .admit({ key: "one", bytes: 1, failed }, () =>
        Deferred.succeed(published, undefined).pipe(
          Effect.andThen(Deferred.await(release)),
          Effect.as("published"),
        ),
      )
      .pipe(Effect.forkScoped);
    yield* Deferred.await(published);
    const interrupted = yield* Fiber.interrupt(admission).pipe(
      Effect.forkScoped({ startImmediately: true }),
    );
    yield* Deferred.succeed(release, undefined);
    yield* Fiber.join(interrupted);
    yield* coordinator.flush;
    expect(written).toEqual(["published"]);
  }),
);
