import { EnvironmentRegistry, EnvironmentSupervisor } from "@goat2/client-runtime/connection";
import { createEnvironmentCommand, squashAtomCommandFailure } from "@goat2/client-runtime/state/runtime";
import type { EnvironmentId } from "@goat2/contracts";
import type { UsageLimitRecovery } from "@goat2/client";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Stream from "effect/Stream";
import * as SubscriptionRef from "effect/SubscriptionRef";
import { AsyncResult, Atom } from "effect/reactivity";
import { useEffect, useMemo, useState } from "react";
import { connectionAtomRuntime } from "../../connection/runtime";
import { appAtomRegistry } from "../../state/atom-registry";
import { useAtomCommand } from "../../state/use-atom-command";

// undefined: this connection cannot tell (no session yet, or not a GOAT 2 host); null: a GOAT 2 host with no recovery.
type Known = UsageLimitRecovery | null | undefined;

const recoveryAtom = (environmentId: EnvironmentId, threadId: string) => connectionAtomRuntime.atom(
  Stream.unwrap(Effect.gen(function* () {
    const registry = yield* EnvironmentRegistry.EnvironmentRegistry;
    return registry.followStream(environmentId, Stream.unwrap(Effect.gen(function* () {
      const supervisor = yield* EnvironmentSupervisor.EnvironmentSupervisor;
      return SubscriptionRef.changes(supervisor.session).pipe(Stream.switchMap((session) => {
        if (Option.isNone(session)) return Stream.succeed<Known>(undefined);
        const client = session.value.client as unknown as Record<string, ((input: { threadId: string }) => Stream.Stream<UsageLimitRecovery | null, unknown>) | undefined>;
        const subscribe = client["goat2.subscribeUsageLimitRecovery"];
        return subscribe ? subscribe({ threadId }) : Stream.succeed<Known>(undefined);
      }));
    })));
  })),
);

type RecoveryAction = { threadId: string; runId?: string; requestId?: string; action: "retry" | "dismiss" };
const recoveryCommand = createEnvironmentCommand(connectionAtomRuntime, {
  label: "recover usage limit",
  execute: Effect.fn("MobileUsageLimitRecovery.action")(function* (input: RecoveryAction) {
    const supervisor = yield* EnvironmentSupervisor.EnvironmentSupervisor;
    const session = yield* SubscriptionRef.get(supervisor.session);
    if (Option.isNone(session)) return yield* Effect.fail(new Error("Environment is not connected."));
    const method = (session.value.client as unknown as Record<string, ((input: RecoveryAction) => Effect.Effect<unknown, unknown>) | undefined>)[input.action === "retry" ? "goat2.retryUsageLimit" : "goat2.dismissUsageLimit"];
    if (!method) return yield* Effect.fail(new Error("Usage limit recovery is unavailable."));
    return yield* method(input);
  }),
});

export function useGoat2UsageLimitRecovery(environmentId: EnvironmentId, threadId: string) {
  const atom = useMemo(() => recoveryAtom(environmentId, threadId), [environmentId, threadId]);
  const [current, setCurrent] = useState<{ atom: typeof atom; value: Known } | null>(null);
  const command = useAtomCommand(recoveryCommand, { reportFailure: false });
  useEffect(() => {
    const apply = (result: AsyncResult.AsyncResult<Known, unknown>) => {
      const value = AsyncResult.isSuccess(result) ? result.value : undefined;
      // A live subscription that closes while another still holds the thread reports "unknown" for a moment: keep the
      // last answer the host gave rather than letting the failed run's runtime fields bring a dismissed card back.
      setCurrent((prev) => (value === undefined && prev?.atom === atom ? prev : { atom, value }));
    };
    apply(appAtomRegistry.get(atom));
    return appAtomRegistry.subscribe(atom, apply);
  }, [atom]);
  async function run(input: RecoveryAction) {
    const result = await command({ environmentId, input });
    if (AsyncResult.isFailure(result)) {
      const cause = squashAtomCommandFailure(result);
      throw cause instanceof Error ? cause : new Error(String(cause));
    }
  }
  return {
    recovery: current?.atom === atom ? current.value : undefined,
    retry: (runId: string) => run({ threadId, runId, action: "retry" }),
    dismiss: (requestId: string) => run({ threadId, requestId, action: "dismiss" }),
  };
}
