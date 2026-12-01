import type { AuthEnvironmentScope, DesktopSshEnvironmentTarget } from "@goat/contracts";
import type * as SshTunnel from "@goat/ssh/tunnel";
import * as Effect from "effect/Effect";

import { failure, type SshRemoteDispatchError } from "./dispatchFailure.ts";
import { SESSION_TTL } from "./dispatchSessions.ts";
import { pendingRuntimeMessage } from "./sshEnvironmentRoute.ts";

export function makeHubProxyAccess(deps: {
  readonly manager: SshTunnel.SshEnvironmentManagerShape;
  readonly connected: Set<string>;
  readonly agentConnection: { readonly reuseWhileRefreshPending: true };
  readonly readyCloudTarget: (
    target: DesktopSshEnvironmentTarget,
    wake: boolean,
  ) => Effect.Effect<void, SshRemoteDispatchError>;
  readonly withRuntime: <A, E>(
    effect: Effect.Effect<A, E, SshTunnel.SshEnvironmentEffectContext>,
  ) => Effect.Effect<A, E>;
  readonly unavailable: (
    alias: string,
  ) => <A, E, R>(effect: Effect.Effect<A, E, R>) => Effect.Effect<A, SshRemoteDispatchError, R>;
}) {
  const proxyEndpoint = Effect.fn("SshRemoteDispatch.proxyEndpoint")(function* (
    target: DesktopSshEnvironmentTarget,
  ) {
    yield* deps.readyCloudTarget(target, false);
    const bootstrap = yield* deps
      .withRuntime(
        deps.manager.ensureEnvironment(target, { ...deps.agentConnection, keyOnly: true }),
      )
      .pipe(deps.unavailable(target.alias));
    if ("type" in bootstrap)
      return yield* failure(
        "host_unavailable",
        pendingRuntimeMessage(target.alias, bootstrap.pending),
      );
    deps.connected.add(target.alias);
    return { httpBaseUrl: bootstrap.httpBaseUrl, wsBaseUrl: bootstrap.wsBaseUrl };
  });

  const activeProxyEndpoint = (target: DesktopSshEnvironmentTarget) =>
    deps.manager.activeEndpoint
      ? deps.manager.activeEndpoint(target)
      : Effect.sync(() => undefined);

  const issueProxySession = Effect.fn("SshRemoteDispatch.issueProxySession")(function* (
    target: DesktopSshEnvironmentTarget,
    scopes: ReadonlyArray<AuthEnvironmentScope>,
  ) {
    yield* deps.readyCloudTarget(target, false);
    return yield* deps
      .withRuntime(
        deps.manager.issueClientSession(target, {
          subject: "hub-proxy",
          label: "GOAT hub proxy",
          ttl: SESSION_TTL,
          scopes,
        }),
      )
      .pipe(deps.unavailable(target.alias));
  });

  return { proxyEndpoint, activeProxyEndpoint, issueProxySession };
}
