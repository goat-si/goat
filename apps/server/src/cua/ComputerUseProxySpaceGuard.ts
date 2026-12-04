// @effect-diagnostics preferSchemaOverJson:off -- Stable local keys for a window and its sorted Space IDs.
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import { proxyCallAdmission } from "./ComputerUseLeaseCallPermissions.ts";
import { reservationRefusal } from "./ComputerUseLeaseMessages.ts";
import { refusal, type JsonRpcId } from "./ComputerUseLeaseResponses.ts";
import type { Envelope } from "./ComputerUseLeaseProtocol.ts";
import type { ListedApp } from "./ComputerUseScope.ts";
import type { makeProxyChecks } from "./ComputerUseLeaseProxyChecks.ts";
import type { Running } from "./ComputerUseLeaseProxyLifecycle.ts";
import type { LeaseProxyOptions } from "./ComputerUseLeaseProxyOptions.ts";
import { spaceCheckTarget, switchDestination } from "./ComputerUseSpacePolicy.ts";

export const makeProxySpaceGuard = (
  host: Pick<LeaseProxyOptions<never, never>, "controlId" | "reservation" | "bundleIds">,
  readSpace: ReturnType<typeof makeProxyChecks>["readSpace"],
) => {
  const checkSpace = Effect.fn("ComputerUseLeaseProxy.checkSpace")(function* (input: {
    name: string;
    args: unknown;
    current: Running;
    reservationId: string | undefined;
    stillCurrent: () => boolean;
    cancel?: Deferred.Deferred<void> | undefined;
    confirm: (ticket: string) => Effect.Effect<ReturnType<typeof proxyCallAdmission>>;
  }) {
    const { name, current, reservationId, stillCurrent } = input;
    const target = spaceCheckTarget(input);
    const blocked = { allowed: false, deadline: Infinity };
    if (!target || !stillCurrent()) return blocked;
    const window = yield* readSpace(current, target);
    if (window?.on_current_space === true) return { ...blocked, allowed: true };
    const destination = switchDestination(window);
    if (name !== "bring_to_front" || !destination || !reservationId || !stillCurrent())
      return blocked;
    const ticket = {
      action: "validate",
      controlId: host.controlId,
      connectionId: current.connectionId,
      reservationId,
    } as const;
    const request = yield* host.reservation({ ...ticket, spaceSwitch: destination });
    if (request.status !== "refused" || !request.spaceSwitchHandoffId || !stillCurrent())
      return blocked;
    // Keep the original tool call alive so a person can answer on the same driver generation.
    const wait = host.reservation({
      ...ticket,
      spaceSwitch: { ...destination, handoffId: request.spaceSwitchHandoffId },
    });
    const decision = yield* input.cancel
      ? Effect.raceFirst(wait, Deferred.await(input.cancel).pipe(Effect.as(undefined)))
      : wait;
    if (
      decision?.status !== "admitted" ||
      decision.reservationId !== reservationId ||
      decision.spaceSwitchApproved !== true ||
      !decision.permissions ||
      !stillCurrent()
    )
      return blocked;

    const latest = yield* input.confirm(reservationId);
    if (latest.refused || !stillCurrent()) return blocked;
    const fresh = yield* readSpace(current, target);
    return {
      allowed:
        fresh?.process_instance === destination.processInstance &&
        (fresh?.on_current_space === true ||
          JSON.stringify(switchDestination(fresh)) === JSON.stringify(destination)),
      deadline: Math.min(decision.permissions.validUntilMillis, latest.deadline),
    };
  });

  return Effect.fn("ComputerUseLeaseProxy.confirmDispatch")(function* (input: {
    id: JsonRpcId;
    message: Envelope;
    current: Running;
    reservationId: string | undefined;
    requireConfirmation: boolean;
    checkCurrentSpace: boolean;
    stillCurrent: () => boolean;
    cancel?: Deferred.Deferred<void> | undefined;
    listed: ReadonlyMap<number, ListedApp>;
  }) {
    const { id, message, current, reservationId, stillCurrent, listed } = input;
    let deadline = Infinity;
    let needsSpace = input.checkCurrentSpace;
    const confirm = (ticket: string) =>
      host
        .reservation({
          action: "validate",
          controlId: host.controlId,
          connectionId: current.connectionId,
          reservationId: ticket,
        })
        .pipe(
          Effect.map((decision) =>
            proxyCallAdmission(id, message, decision, listed, host.bundleIds, ticket),
          ),
        );
    if (input.requireConfirmation && reservationId !== undefined) {
      const result = yield* confirm(reservationId);
      if (result.refused || !stillCurrent()) return result;
      needsSpace ||= result.checkCurrentSpace === true;
      deadline = result.deadline;
    }
    if (needsSpace) {
      const name = message.params?.name;
      const result =
        typeof name === "string"
          ? yield* checkSpace({
              name,
              args: message.params?.arguments,
              current,
              reservationId,
              stillCurrent,
              confirm,
              cancel: input.cancel,
            })
          : undefined;
      if (!result?.allowed)
        return {
          deadline,
          refused: refusal(
            "none",
            id,
            message.method,
            "space_switch_blocked",
            reservationRefusal("space_switch_blocked", undefined),
          ),
        };
      deadline = Math.min(deadline, result.deadline);
    }
    return { refused: undefined, deadline };
  });
};
