// @effect-diagnostics preferSchemaOverJson:off -- Stable local keys for a window and its sorted Space IDs.
import type { ComputerUsePrimitiveRequest } from "@goat/contracts";
import * as Clock from "effect/Clock";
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

/** A screen cell ending or being cancelled must release the serialized primitive worker. */
export const stopSpaceApproval = (
  options: Pick<
    LeaseProxyOptions<never, never>,
    "subscribePrimitiveCancels" | "primitiveCancelled"
  >,
  primitive: ComputerUsePrimitiveRequest | undefined,
  cancel: Deferred.Deferred<void> | undefined,
  ended: Effect.Effect<unknown>,
) => {
  if (!primitive) return cancel ? Effect.raceFirst(Deferred.await(cancel), ended) : ended;
  const cancelled = Effect.callback<void>((resume) => {
    const stop = () => resume(Effect.void);
    const unsubscribe = options.subscribePrimitiveCancels?.((id) => {
      if (id === primitive.requestId) stop();
    });
    if (options.primitiveCancelled?.(primitive.requestId)) stop();
    return Effect.sync(() => unsubscribe?.());
  });
  const expires = Clock.currentTimeMillis.pipe(
    Effect.flatMap((now) => Effect.sleep(Math.max(0, primitive.deadlineMillis - now))),
  );
  return Effect.raceFirst(Effect.raceFirst(cancelled, expires), ended);
};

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
    stopWaiting: Effect.Effect<unknown>;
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
    // The HTTP request owns the card, including withdrawing it if the proxy stops waiting.
    const wait = host.reservation({ ...ticket, spaceSwitch: destination });
    const decision = yield* Effect.raceFirst(wait, input.stopWaiting.pipe(Effect.as(undefined)));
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
    stopWaiting: Effect.Effect<unknown>;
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
              stopWaiting: input.stopWaiting,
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
