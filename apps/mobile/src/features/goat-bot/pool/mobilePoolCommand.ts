import { EnvironmentSupervisor } from "@goat2/client-runtime/connection";
import { createEnvironmentCommand } from "@goat2/client-runtime/state/runtime";
import type { EnvironmentId } from "@goat2/contracts";
import { GOAT2_POOL_PRIMARY_SET_METHOD, poolPrimaryFailure, type PoolPrimaryOutcome } from "@goat2/client/pool-brain";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import { AsyncResult } from "effect/reactivity";
import * as SubscriptionRef from "effect/SubscriptionRef";
import { connectionAtomRuntime } from "../../../connection/runtime";
import { useAtomCommand } from "../../../state/use-atom-command";

type DynamicClient = Record<string, ((payload: unknown) => Effect.Effect<unknown, unknown>) | undefined>;
export const setMobilePoolPrimaryCommand = createEnvironmentCommand(connectionAtomRuntime, {
  label: "pool primary",
  execute: Effect.fn("MobilePool.primary")(function* (input: { readonly primary: string | null }) {
    const supervisor = yield* EnvironmentSupervisor.EnvironmentSupervisor;
    const session = yield* SubscriptionRef.get(supervisor.session);
    if (Option.isNone(session)) return { ok: false, message: null } as const;
    const method = (session.value.client as unknown as DynamicClient)[GOAT2_POOL_PRIMARY_SET_METHOD];
    if (typeof method !== "function") return { ok: false, message: null } as const;
    return yield* method(input).pipe(Effect.catch((error) => Effect.succeed(poolPrimaryFailure(error))));
  }),
});

export function validatePoolOutcome(value: unknown): PoolPrimaryOutcome {
  if (typeof value === "object" && value !== null && "ok" in value) {
    if (value.ok === true && "primarySet" in value && (typeof value.primarySet === "string" || value.primarySet === null)) return { ok: true, primarySet: value.primarySet };
    if (value.ok === false && "message" in value && (typeof value.message === "string" || value.message === null)) return { ok: false, message: value.message };
  }
  return { ok: false, message: null };
}

export function useSetMobilePoolPrimary(environmentId: EnvironmentId | null) {
  const call = useAtomCommand(setMobilePoolPrimaryCommand, { reportFailure: false });
  return async (primary: string | null): Promise<PoolPrimaryOutcome> => {
    if (environmentId === null) return { ok: false, message: null };
    const result = await call({ environmentId, input: { primary } });
    return AsyncResult.isSuccess(result) ? validatePoolOutcome(result.value) : { ok: false, message: null };
  };
}
