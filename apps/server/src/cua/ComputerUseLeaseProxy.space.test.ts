import { assert, expect, it } from "@effect/vitest";
import {
  type ComputerUsePrimitiveRequest,
  type ComputerUseCallAdmission,
  type ComputerUseCallReservation,
} from "@goat/contracts";
import * as TestClock from "effect/testing/TestClock";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import { active, call, CONTROL, harness } from "./ComputerUseLeaseProxy.testkit.ts";

const target = { pid: 42, window_id: 7 };
const focus = (id: number) => call(id, "bring_to_front", target);

const checked = {
  validUntilMillis: 1_800_000,
  strictInputGuards: false,
  checkCurrentSpace: true,
} as const;
const decide = (v: ComputerUseCallReservation): ComputerUseCallAdmission => {
  if (v.action === "reserve")
    return { status: "admitted", reservationId: "checked", permissions: checked };
  if (v.action === "validate")
    return {
      status: "admitted",
      reservationId: v.reservationId,
      permissions: checked,
      ...(v.spaceSwitch ? { spaceSwitchApproved: true } : {}),
    };
  return { status: "released" };
};
const answerList = (
  h: Effect.Success<ReturnType<typeof harness>>,
  current: boolean | null,
  instance = "instance:123",
) =>
  Effect.gen(function* () {
    const list = yield* h.nextToDriver;
    assert.deepEqual(list.params, { name: "list_windows", arguments: { pid: 42 } });
    yield* h.reply(
      JSON.stringify({
        jsonrpc: "2.0",
        id: list.id,
        result: {
          structuredContent: {
            windows: [
              {
                ...target,
                layer: 0,
                on_current_space: current,
                current_space_id: 2,
                space_ids: [current ? 2 : 8],
                process_instance: instance,
              },
            ],
          },
        },
      }),
    );
  });
it.effect(
  "checks immediately before dispatch even when strict guards are off and an approval cannot follow a replaced process",
  () =>
    Effect.gen(function* () {
      const answer = yield* Deferred.make<void>();
      const waiting = yield* Deferred.make<void>();
      let decline = true;
      const h = yield* harness({
        reservation: (v) =>
          Effect.gen(function* () {
            if (v.action === "validate" && v.spaceSwitch) {
              yield* Deferred.succeed(waiting, undefined);
              yield* Deferred.await(answer);
              if (decline) return { status: "refused", detail: "space_switch_blocked" } as const;
            }
            return decide(v);
          }),
      });
      yield* h.push({ ...active(), strictInputGuards: false });
      yield* h.applied;
      yield* h.send(focus(1));
      yield* answerList(h, false);
      yield* Deferred.await(waiting);
      assert.equal(yield* h.driverQueued, 0);
      assert.equal(yield* h.providerQueued, 0);
      yield* Deferred.succeed(answer, undefined);
      expect(yield* h.nextToProvider).toMatchObject({
        id: 1,
        result: { isError: true, structuredContent: { detail: "space_switch_blocked" } },
      });
      decline = false;
      yield* h.send(focus(2));
      yield* answerList(h, false);
      yield* answerList(h, false, "replacement");
      expect(yield* h.nextToProvider).toMatchObject({
        id: 2,
        result: { isError: true, structuredContent: { detail: "space_switch_blocked" } },
      });
      yield* h.send(focus(3));
      yield* answerList(h, null);
      expect(yield* h.nextToProvider).toMatchObject({ id: 3, result: { isError: true } });
      yield* h.send(focus(4));
      yield* answerList(h, true);
      assert.deepEqual(yield* h.nextToDriver, JSON.parse(focus(4)));
      yield* h.reply(JSON.stringify({ jsonrpc: "2.0", id: 4, result: { content: [] } }));
      yield* h.nextToProvider;
      yield* h.send(focus(6));
      yield* answerList(h, false);
      yield* answerList(h, false);
      assert.deepEqual(yield* h.nextToDriver, JSON.parse(focus(6)));
      assert.equal(
        h.reservations.filter((c) => c.action === "release" && c.notSent === true).length,
        3,
      );
    }),
);

it.effect(
  "cancelling a pending MCP focus request releases the ticket before the person answers",
  () =>
    Effect.gen(function* () {
      const waiting = yield* Deferred.make<void>();
      const person = yield* Deferred.make<void>();
      const h = yield* harness({
        reservation: (request) =>
          Effect.gen(function* () {
            if (request.action === "validate" && request.spaceSwitch) {
              yield* Deferred.succeed(waiting, undefined);
              yield* Deferred.await(person);
            }
            return decide(request);
          }),
      });
      yield* h.push({ ...active(), strictInputGuards: false });
      yield* h.applied;
      yield* h.send(focus(9));
      yield* answerList(h, false);
      yield* Deferred.await(waiting);
      yield* h.send(
        JSON.stringify({
          jsonrpc: "2.0",
          method: "notifications/cancelled",
          params: { requestId: 9 },
        }),
      );
      assert.equal((yield* h.nextToDriver).method, "notifications/cancelled");
      assert.isTrue(h.reservations.some((r) => r.action === "release" && r.notSent === true));
      yield* Deferred.succeed(person, undefined);
      assert.equal(yield* h.driverQueued, 0);
    }),
);

it.effect.each(["cancel", "deadline", "approve"] as const)(
  "a protected screen focus releases the worker on %s and keeps the post-dispatch cap",
  (outcome) =>
    Effect.gen(function* () {
      const requested = yield* Deferred.make<void>();
      const person = yield* Deferred.make<void>();
      const h = yield* harness({
        reservation: (v) =>
          Effect.gen(function* () {
            if (v.action === "validate" && v.spaceSwitch) {
              yield* Deferred.succeed(requested, undefined);
              yield* Deferred.await(person);
            }
            if (v.action === "reserve" && v.name === "list_windows")
              return {
                status: "admitted",
                reservationId: "read",
                permissions: { validUntilMillis: 60000, strictInputGuards: false },
              } as const;
            return decide(v);
          }),
      });
      yield* h.push({ ...active(), strictInputGuards: false });
      const driver = yield* h.driverStarted;
      const primitive: ComputerUsePrimitiveRequest = {
        state: "primitive-request",
        registrationId: "reg",
        controlId: CONTROL,
        connectionGeneration: driver.connectionId,
        runId: "run",
        turnId: "turn",
        requestId: "focus",
        callId: 1,
        deadlineMillis: 30_000,
        tool: "bring_to_front",
        args: target,
      };
      yield* h.sendPrimitive(primitive);
      yield* answerList(h, false);
      yield* Deferred.await(requested);
      yield* TestClock.adjust("4 seconds");
      if (outcome === "cancel") yield* h.cancelPrimitive("focus");
      if (outcome === "deadline") yield* TestClock.adjust("26 seconds");
      if (outcome === "approve") {
        yield* Deferred.succeed(person, undefined);
        yield* answerList(h, false);
        assert.deepEqual((yield* h.nextToDriver).params, {
          name: "bring_to_front",
          arguments: target,
        });
        yield* TestClock.adjust("3 seconds");
        assert.equal((yield* h.primitiveReply).status, "unknown_outcome");
        return;
      }
      assert.equal((yield* h.primitiveReply).status, "not_started");
      yield* h.sendPrimitive({
        ...primitive,
        requestId: "read",
        callId: 2,
        deadlineMillis: 60_000,
        tool: "list_windows",
        args: { pid: 42 },
      });
      assert.deepEqual((yield* h.nextToDriver).params, {
        name: "list_windows",
        arguments: { pid: 42 },
      });
    }),
);

it.effect("pausing the driver withdraws its pending MCP Space approval", () =>
  Effect.gen(function* () {
    const requested = yield* Deferred.make<void>();
    const withdrawn = yield* Deferred.make<void>();
    const h = yield* harness({
      reservation: (v) =>
        v.action === "validate" && v.spaceSwitch
          ? Deferred.succeed(requested, undefined).pipe(
              Effect.andThen(Effect.never),
              Effect.onInterrupt(() => Deferred.succeed(withdrawn, undefined)),
            )
          : Effect.succeed(decide(v)),
    });
    yield* h.push({ ...active(), strictInputGuards: false });
    yield* h.applied;
    yield* h.send(focus(11));
    yield* answerList(h, false);
    yield* Deferred.await(requested);
    yield* h.push({ state: "paused", controlId: CONTROL, reason: "human_input" });
    yield* Deferred.await(withdrawn);
    expect(yield* h.nextToProvider).toMatchObject({ id: 11, result: { isError: true } });
  }),
);
