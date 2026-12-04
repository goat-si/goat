import {
  type ComputerUseCallReservation,
  type ComputerUseCallAdmission,
  type ThreadId,
} from "@goat/contracts";
import * as DateTime from "effect/DateTime";
import * as Option from "effect/Option";
import * as Effect from "effect/Effect";
import { ApprovalHandoffs } from "../handoffs/ApprovalHandoffs.ts";
import { spaceCheckTarget } from "./ComputerUseSpacePolicy.ts";

type Reserve = Extract<ComputerUseCallReservation, { action: "reserve" }>;
type Proof = NonNullable<
  Extract<ComputerUseCallReservation, { action: "validate" }>["spaceSwitch"]
>;
const blocked = { status: "refused", detail: "space_switch_blocked" } as const;

/** Only bringing the named window forward may spend this approval. It never approves typing or clicking. */
export const approveSpaceSwitch = Effect.fn("ComputerUse.approveSpaceSwitch")(function* (
  threadId: ThreadId,
  call: Reserve,
  proof: Proof,
  admitted: Extract<ComputerUseCallAdmission, { status: "admitted" }>,
  waitForPerson = false,
) {
  const window = spaceCheckTarget(call);
  if (
    call.name !== "bring_to_front" ||
    !window ||
    !admitted.reservationId ||
    admitted.permissions?.checkCurrentSpace !== true
  )
    return blocked;
  const available = yield* Effect.serviceOption(ApprovalHandoffs);
  if (Option.isNone(available)) return blocked;
  const approvals = available.value;
  const targetPath = "computer_use.switch_space";
  const binding = {
    reservationId: admitted.reservationId,
    controlId: call.controlId,
    connectionId: call.connectionId,
    interruptions: call.interruptions,
    idleEpoch: call.idleEpoch,
    ...window,
    processInstance: proof.processInstance,
    currentSpace: proof.currentSpace,
    targetSpaces: proof.targetSpaces,
  };
  if (proof.handoffId !== undefined) {
    const input = {
      threadId,
      handoffId: proof.handoffId,
      targetPath,
      binding,
      ...(waitForPerson ? { waitUntil: DateTime.add(yield* DateTime.now, { minutes: 2 }) } : {}),
    };
    return yield* approvals.verify(input).pipe(
      Effect.andThen(
        approvals.markUsed({
          threadId,
          handoffId: proof.handoffId,
          action: targetPath,
          once: true,
        }),
      ),
      Effect.as({ ...admitted, spaceSwitchApproved: true as const }),
      Effect.orElseSucceed(() => blocked),
    );
  }
  const app = call.appLabel?.name ?? call.app ?? `pid ${window.pid}`;
  const handoff = yield* approvals.request({
    threadId,
    targetPath,
    binding,
    title: "Allow one macOS Space switch?",
    reason: `Bringing window ${window.windowId} of ${app} forward may move you to a different Space. Approve to allow this window to come forward once, or decline to stay here.`,
    location: app,
    expiresAt: DateTime.add(yield* DateTime.now, { minutes: 2 }),
  });
  return { ...blocked, spaceSwitchHandoffId: handoff.handoffId };
});
