import { EnvironmentSupervisor } from "@goat2/client-runtime/connection";
import {
  GOAT2_SCOPED_USAGE_LEDGER_METHOD,
  type Goat2ScopedUsageLedgerInput,
  type Goat2ScopedUsageLedgerResult,
} from "@goat2/client-runtime/goat2/usage-ledger";
import { createEnvironmentCommand } from "@goat2/client-runtime/state/runtime";
import type { EnvironmentId } from "@goat2/contracts";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import { AsyncResult } from "effect/reactivity";
import * as SubscriptionRef from "effect/SubscriptionRef";
import { useCallback } from "react";

import { connectionAtomRuntime } from "../connection/runtime";
import { useAtomCommand } from "./use-atom-command";

type DynamicClient = Record<
  string,
  ((payload?: unknown) => Effect.Effect<unknown, unknown>) | undefined
>;

const UNSUPPORTED: Goat2ScopedUsageLedgerResult = { status: "unsupported" };
const FAILED: Goat2ScopedUsageLedgerResult = { status: "failed" };

/**
 * query_usage with machine or fleet through one connected host (goat2.scopedUsageLedger). A server without the
 * method (not GOAT 2, or older) answers unsupported; no session yet answers failed.
 */
export const readScopedUsageLedgerCommand = createEnvironmentCommand(connectionAtomRuntime, {
  label: "read machine usage",
  execute: Effect.fn("MobileScopedUsageLedger.read")(function* (input: Goat2ScopedUsageLedgerInput) {
    const supervisor = yield* EnvironmentSupervisor.EnvironmentSupervisor;
    const session = yield* SubscriptionRef.get(supervisor.session);
    if (Option.isNone(session)) return FAILED;
    const method = (session.value.client as unknown as DynamicClient)[GOAT2_SCOPED_USAGE_LEDGER_METHOD];
    if (typeof method !== "function") return UNSUPPORTED;
    return yield* method(input).pipe(
      Effect.map((value) => value as Goat2ScopedUsageLedgerResult),
      Effect.catch(() => Effect.succeed(FAILED)),
    );
  }),
});

export type ScopedUsageLedgerReader = (
  environmentId: EnvironmentId,
  input: Goat2ScopedUsageLedgerInput,
) => Promise<Goat2ScopedUsageLedgerResult>;

/** Reads a scoped ledger through one environment; every outcome is a status, never a rejection. */
export function useScopedUsageLedgerReader(): ScopedUsageLedgerReader {
  const read = useAtomCommand(readScopedUsageLedgerCommand, { reportFailure: false });
  return useCallback(
    (environmentId, input) =>
      read({ environmentId, input }).then(
        (result) => (AsyncResult.isSuccess(result) ? result.value : FAILED),
        () => FAILED,
      ),
    [read],
  );
}
