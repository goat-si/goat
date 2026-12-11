// The Pool's primary computer on the phone (W2-Pool Step 3): pool_primary_set as the goat2.poolPrimarySet session
// method. The host answers it on a phone socket with the settings:write scope (phone_policy.rs) and only while it sends
// host_status.poolBrain; the session feeds that status into @goat2/client/pool-brain (session.ts), which the phone's
// Bot screens read. The frame, the outcome and the method name are @goat2/client/pool-brain.
import {
  GOAT2_POOL_PRIMARY_SET_METHOD,
  poolPrimaryFailure,
  poolPrimaryOutcomeFromValue,
  poolPrimarySetFrame,
  type PoolPrimaryOutcome,
} from "@goat2/client/pool-brain";
import * as Effect from "effect/Effect";
import type { Goat2Wire } from "./threadRegistry.ts";

/** Names the primary computer (null: Auto); a refusal or a dropped socket answers ok false with the host's reason. */
export function setGoat2PoolPrimary(wire: Goat2Wire, input: unknown): Effect.Effect<PoolPrimaryOutcome> {
  const primary = (input as { readonly primary?: unknown } | null | undefined)?.primary;
  if (primary !== null && primary !== undefined && (typeof primary !== "string" || primary.trim() === "")) {
    return Effect.succeed<PoolPrimaryOutcome>({ ok: false, message: null });
  }
  return wire.command(poolPrimarySetFrame(typeof primary === "string" ? primary : null)).pipe(
    Effect.map(poolPrimaryOutcomeFromValue),
    Effect.catch((error: unknown) => Effect.succeed(poolPrimaryFailure(error))),
  );
}

export const registerGoat2PoolBrainMethods = () => ({
  [GOAT2_POOL_PRIMARY_SET_METHOD]: (wire: Goat2Wire, input: unknown) => setGoat2PoolPrimary(wire, input),
});
