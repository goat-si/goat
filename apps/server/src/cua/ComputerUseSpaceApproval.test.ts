import { assert, it } from "@effect/vitest";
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
const blocked = { status: "refused", detail: "space_switch_blocked" } as const;
it.effect(
  "a person's approval covers one focus request to the same process, window and Spaces",
  () =>
    withApprovals(({ approvals, handoffs }) =>
      Effect.gen(function* () {
        const request = yield* approveSpaceSwitch(threadId, call, proof, admitted);
        assert.ok("spaceSwitchHandoffId" in request);
        const handoffId = request.spaceSwitchHandoffId;
        const retry = { ...proof, handoffId };
        assert.deepEqual(yield* approveSpaceSwitch(threadId, call, retry, admitted), blocked);
        yield* handoffs.respond({ threadId, handoffId, action: "completed" }, person);
        for (const changed of [
          { ...proof, processInstance: "new pid owner" },
          { ...proof, currentSpace: 2 },
          { ...proof, targetSpaces: [9] },
        ])
          assert.deepEqual(
            yield* approveSpaceSwitch(threadId, call, { ...changed, handoffId }, admitted),
            blocked,
          );
        for (const changed of [
          { ...call, name: "press_key" },
          { ...call, args: { pid: 42, window_id: 8 } },
          { ...call, interruptions: 1 },
          { ...call, connectionId: "another" },
        ])
          assert.deepEqual(yield* approveSpaceSwitch(threadId, changed, retry, admitted), blocked);
        assert.deepEqual(
          yield* approveSpaceSwitch(threadId, call, retry, {
            ...admitted,
            reservationId: "other ticket",
          }),
          blocked,
        );
        const results = yield* Effect.all(
          [
            approveSpaceSwitch(threadId, call, retry, admitted),
            approveSpaceSwitch(threadId, call, retry, admitted),
          ],
          { concurrency: 2 },
        );
        assert.equal(results.filter((result) => result.status === "admitted").length, 1);
        assert.deepEqual(yield* approveSpaceSwitch(threadId, call, retry, admitted), blocked);
      }).pipe(Effect.provideService(ApprovalHandoffs, approvals)),
    ),
);

it.effect("the active call can wait while a person reads the card", () =>
  withApprovals(({ approvals, handoffs }) =>
    Effect.gen(function* () {
      const opened = yield* approveSpaceSwitch(threadId, call, proof, admitted);
      assert.ok("spaceSwitchHandoffId" in opened);
      const handoffId = opened.spaceSwitchHandoffId;
      const held = yield* approveSpaceSwitch(
        threadId,
        call,
        { ...proof, handoffId },
        admitted,
        true,
      ).pipe(Effect.forkChild);
      yield* TestClock.adjust("2 seconds");
      assert.isUndefined(held.pollUnsafe());
      yield* handoffs.respond({ threadId, handoffId, action: "completed" }, person);
      yield* TestClock.adjust("1 second");
      assert.deepInclude(yield* Fiber.join(held), { spaceSwitchApproved: true });
    }).pipe(Effect.provideService(ApprovalHandoffs, approvals)),
  ),
);
