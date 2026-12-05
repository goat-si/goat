import { assert, it } from "@effect/vitest";
import * as Deferred from "effect/Deferred";
import * as TestClock from "effect/testing/TestClock";
import * as Fiber from "effect/Fiber";
import * as Effect from "effect/Effect";
import { approveSpaceSwitch } from "./ComputerUseSpaceApproval.ts";
import { ApprovalHandoffs } from "../handoffs/ApprovalHandoffs.ts";
import { person, threadId, withApprovals } from "../handoffs/ApprovalHandoffs.testkit.ts";
const call = {
  action: "reserve",
  name: "bring_to_front",
  args: { pid: 42, window_id: 7 },
  controlId: "ctrl",
  connectionId: "conn",
  callId: "one",
  interruptions: 0,
  idleEpoch: 0,
} as const;
const proof = { processInstance: "app:42:12345", currentSpace: 3, targetSpaces: [6] };
const admitted = {
  status: "admitted",
  reservationId: "ticket",
  permissions: { validUntilMillis: 30_000, checkCurrentSpace: true },
} as const;
it.effect("the waiting call consumes only its ticket-bound approval after a person answers", () =>
  withApprovals(({ approvals, handoffs }) =>
    Effect.gen(function* () {
      const opened = yield* Deferred.make<Effect.Success<ReturnType<typeof approvals.request>>>();
      const observed = {
        ...approvals,
        request: (input: Parameters<typeof approvals.request>[0]) =>
          approvals.request(input).pipe(Effect.tap((card) => Deferred.succeed(opened, card))),
      };
      const held = yield* approveSpaceSwitch(threadId, call, proof, admitted).pipe(
        Effect.provideService(ApprovalHandoffs, observed),
        Effect.forkChild,
      );
      const { handoffId } = yield* Deferred.await(opened);
      yield* TestClock.adjust("5 seconds");
      assert.isUndefined(held.pollUnsafe());
      yield* handoffs.respond({ threadId, handoffId, action: "completed" }, person);
      const binding = {
        ...proof,
        reservationId: "ticket",
        controlId: call.controlId,
        connectionId: call.connectionId,
        idleEpoch: call.idleEpoch,
        interruptions: call.interruptions,
        pid: 42,
        windowId: 7,
      };
      const verify = (change: Record<string, unknown>) =>
        approvals.verify({
          threadId,
          handoffId,
          targetPath: "computer_use.switch_space",
          binding: { ...binding, ...change },
        });
      for (const change of [
        { reservationId: "other" },
        { windowId: 8 },
        { processInstance: "replacement" },
        { currentSpace: 5 },
        { targetSpaces: [8] },
      ])
        assert.equal((yield* Effect.result(verify(change)))._tag, "Failure");
      yield* TestClock.adjust("1 second");
      assert.deepInclude(yield* Fiber.join(held), { spaceSwitchApproved: true });
      assert.equal((yield* Effect.result(verify({})))._tag, "Failure");
    }),
  ),
);
it.effect("cancelling the waiting request withdraws its card before a person can approve it", () =>
  withApprovals(({ approvals, handoffs }) =>
    Effect.gen(function* () {
      const opened = yield* Deferred.make<Effect.Success<ReturnType<typeof approvals.request>>>();
      const observed = {
        ...approvals,
        request: (input: Parameters<typeof approvals.request>[0]) =>
          approvals.request(input).pipe(Effect.tap((card) => Deferred.succeed(opened, card))),
      };
      const waiting = yield* approveSpaceSwitch(threadId, call, proof, admitted).pipe(
        Effect.provideService(ApprovalHandoffs, observed),
        Effect.forkChild,
      );
      const { handoffId } = yield* Deferred.await(opened);
      yield* Fiber.interrupt(waiting);
      assert.equal((yield* handoffs.read({ threadId, handoffId })).state, "cancelled");
      assert.equal(
        (yield* Effect.result(
          handoffs.respond({ threadId, handoffId, action: "completed" }, person),
        ))._tag,
        "Failure",
      );
    }),
  ),
);
