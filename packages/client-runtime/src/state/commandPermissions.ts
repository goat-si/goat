import {
  clientRpcRequiredScopes,
  hubProxyHidesClientCall,
  AuthHubProxyScope,
  sessionGrantsScope,
  authScopeRequiredResponse,
  EnvironmentAuthorizationError,
  type EnvironmentId,
  type AuthSessionState,
  type AuthEnvironmentScope,
} from "@goat2/contracts";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import { AsyncResult, Atom, AtomRegistry } from "effect/reactivity";
import type { EnvironmentRegistry } from "../connection/registry.ts";
import { isGoat2PhoneLocalOnlyRpcMethod } from "../goat2/phonePolicy.ts";
import { createEnvironmentSessionAtoms } from "./session.ts";

function makeCommandPermissions<R, E>(
  runtime: Atom.AtomRuntime<EnvironmentRegistry | R, E>,
  method: string,
) {
  const sessions = createEnvironmentSessionAtoms(runtime);
  const requiredScopes = (input?: unknown) => clientRpcRequiredScopes(method, input);
  const hiddenThroughHub = (input?: unknown) =>
    hubProxyHidesClientCall(method, input, requiredScopes(input));
  const localOnlyOnGoat2Phone = (input?: unknown) => isGoat2PhoneLocalOnlyRpcMethod(method, input);
  const atomsByEnvironment = Atom.family((environmentId: EnvironmentId | null) =>
    Atom.family((scopeKey: string) =>
      Atom.make((get) => {
        if (environmentId === null) return false;
        const [scopeList = "", hidden = "", localOnly = ""] = scopeKey.split("|");
        if (
          localOnly === "local" &&
          typeof sessions.preparedConnectionValueAtom === "function"
        ) {
          const prepared = get(sessions.preparedConnectionValueAtom(environmentId));
          if (
            Option.isSome(prepared) &&
            prepared.value?.target?._tag === "Goat2PenConnectionTarget"
          ) {
            return false;
          }
        }
        const scopes = scopeList.split(",").filter(Boolean) as AuthEnvironmentScope[];
        if (scopes.length === 0 && hidden !== "hidden") return true;
        const result = get(sessions.sessionStateAtom(environmentId));
        const session = Option.getOrNull(AsyncResult.value(result));
        // A node reached through a hub: the hub forwards only some actions.
        if (hidden === "hidden" && session?.proxiedByHub === true) return false;
        if (scopes.length === 0) return true;
        return (
          result._tag !== "Failure" &&
          session !== null &&
          scopes.every((scope) => sessionGrantsScope(session, scope))
        );
      }),
    ),
  );
  const permissionAtom = (environmentId: EnvironmentId | null, input?: unknown) =>
    atomsByEnvironment(environmentId)(
      `${requiredScopes(input).join(",")}|${hiddenThroughHub(input) ? "hidden" : ""}|${localOnlyOnGoat2Phone(input) ? "local" : ""}`,
    );
  const authorize = (
    registry: AtomRegistry.AtomRegistry,
    environmentId: EnvironmentId,
    input?: unknown,
  ) =>
    Effect.suspend(() => {
      const scopes = requiredScopes(input);
      const hidden = hiddenThroughHub(input);
      if (
        localOnlyOnGoat2Phone(input) &&
        typeof sessions.preparedConnectionValueAtom === "function"
      ) {
        const prepared = registry.get(sessions.preparedConnectionValueAtom(environmentId));
        if (
          Option.isSome(prepared) &&
          prepared.value?.target?._tag === "Goat2PenConnectionTarget"
        ) {
          return Effect.fail(
            new EnvironmentAuthorizationError({
              ...authScopeRequiredResponse(scopes[0] ?? AuthHubProxyScope),
              message: "This action is only available on the host desktop app.",
            }),
          );
        }
      }
      if (scopes.length === 0 && !hidden) return Effect.void;
      const atom = sessions.sessionStateAtom(environmentId);
      return Effect.scoped(
        Effect.gen(function* () {
          yield* AtomRegistry.mount(registry, atom);
          const session = yield* AtomRegistry.getResult(registry, atom, {
            suspendOnWaiting: false,
          }).pipe(
            Effect.timeoutOption(6_000),
            Effect.orElseSucceed(() => Option.none<AuthSessionState>()),
          );
          if (hidden && Option.isSome(session) && session.value.proxiedByHub === true)
            return yield* Effect.fail(
              new EnvironmentAuthorizationError({
                ...authScopeRequiredResponse(AuthHubProxyScope),
                message: "This action is not available through the hub.",
              }),
            );
          const missing = scopes.find(
            (scope) => Option.isNone(session) || !sessionGrantsScope(session.value, scope),
          );
          if (missing !== undefined)
            return yield* new EnvironmentAuthorizationError({
              ...authScopeRequiredResponse(missing),
              message: `This connection requires ${missing}.`,
            });
        }),
      );
    });
  return { requiredScopes, permissionAtom, authorize };
}

const permissionsByRuntime = new WeakMap<
  object,
  Map<string, ReturnType<typeof makeCommandPermissions>>
>();

export function createCommandPermissions<R, E>(
  runtime: Atom.AtomRuntime<EnvironmentRegistry | R, E>,
  method: string,
) {
  let permissions = permissionsByRuntime.get(runtime);
  if (permissions === undefined) {
    permissions = new Map();
    permissionsByRuntime.set(runtime, permissions);
  }
  const existing = permissions.get(method);
  if (existing !== undefined) return existing;
  const created = makeCommandPermissions(runtime, method);
  permissions.set(method, created);
  return created;
}
