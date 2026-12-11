import {
  AuthDiagnosticsReadScope,
  AuthFilesystemReadScope,
  AuthOrchestrationOperateScope,
  AuthOrchestrationReadScope,
  AuthSessionState,
  authScopeResponse,
  EnvironmentAuthInvalidError,
  EnvironmentScopeRequiredError,
  EnvironmentOperationForbiddenError,
  sessionGrantsScope,
  type AuthEnvironmentScope,
  type EnvironmentId,
  type ServerConfig,
} from "@goat2/contracts";
import * as Cause from "effect/Cause";
import * as Schema from "effect/Schema";
import * as Data from "effect/Data";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Stream from "effect/Stream";
import * as SubscriptionRef from "effect/SubscriptionRef";
import { HttpClient } from "effect/http";
import { AsyncResult, Atom } from "effect/reactivity";

import * as RemoteEnvironmentAuthorization from "../authorization/service.ts";
import * as EnvironmentRegistry from "../connection/registry.ts";
import type { PreparedConnection } from "../connection/model.ts";
import * as EnvironmentSupervisor from "../connection/supervisor.ts";
import * as ManagedRelay from "../relay/managedRelay.ts";
import type { RemoteEnvironmentRequestError } from "../rpc/http.ts";
import type { RpcSession } from "../rpc/session.ts";
import { safeErrorLogAttributes } from "../errors/safeLog.ts";
import { executeAuthenticatedEnvironmentHttpRequest } from "./environmentHttpAuth.ts";
import { followStreamInEnvironment } from "./environmentStreams.ts";

/** @public Required to name the error in consumers' inferred session results. */
export class SessionHttpClientUnavailable extends Data.TaggedError(
  "SessionHttpClientUnavailable",
) {}

function initialConfigOption<E>(
  initialConfig: Effect.Effect<ServerConfig, E>,
): Effect.Effect<Option.Option<ServerConfig>> {
  return initialConfig.pipe(
    Effect.asSome,
    Effect.catch((error) =>
      Effect.logWarning("Could not load the initial environment configuration.").pipe(
        Effect.annotateLogs({ ...safeErrorLogAttributes(error) }),
        Effect.as(Option.none<ServerConfig>()),
      ),
    ),
  );
}

const DEFAULT_SESSION_STATE_TIMEOUT_MS = 6_000;
const MAX_SESSION_STATE_TIMEOUT_MS = 60_000;
const SESSION_STATE_RETRY_BASE_MS = 2_000;
const SESSION_STATE_RETRY_MAX_MS = 60_000;

/**
 * Fallback scopes for older GOAT 2 hosts whose `phone_hello` omits `scopes` (or test stub
 * sessions without `sessionState`). Newer hosts advertise authoritative scopes in `phone_hello`.
 */
const GOAT2_PEN_SESSION_SCOPES: ReadonlyArray<AuthEnvironmentScope> = [
  AuthOrchestrationReadScope,
  AuthOrchestrationOperateScope,
  AuthDiagnosticsReadScope,
  AuthFilesystemReadScope,
];

/**
 * Legacy-host fallback `AuthSessionState` for GOAT 2 Pen targets when the connected `RpcSession`
 * does not supply host-authoritative `sessionState` from `phone_hello.scopes`.
 */
const GOAT2_PEN_SESSION_STATE: AuthSessionState = Schema.decodeUnknownSync(AuthSessionState)({
  authenticated: true,
  auth: {
    policy: "loopback-browser",
    bootstrapMethods: ["one-time-token"],
    sessionMethods: ["browser-session-cookie", "bearer-access-token"],
    sessionCookieName: "goat-session",
  },
  ...authScopeResponse(GOAT2_PEN_SESSION_SCOPES),
});

const isSessionRejectionError = Schema.is(
  Schema.Union([
    EnvironmentAuthInvalidError,
    EnvironmentScopeRequiredError,
    EnvironmentOperationForbiddenError,
  ]),
);
const isSessionResponse = Schema.is(AuthSessionState);
const isUndeclaredStatusError = Schema.is(
  Schema.TaggedStruct("RemoteEnvironmentAuthUndeclaredStatusError", { status: Schema.Number }),
);
const isAuthFetchError = Schema.is(
  Schema.TaggedStruct("RemoteEnvironmentAuthFetchError", { cause: Schema.Unknown }),
);

export function sessionDeniesScope(
  result: AsyncResult.AsyncResult<AuthSessionState, unknown>,
  scope: AuthEnvironmentScope,
): boolean {
  if (result._tag === "Success") {
    const session = result.value;
    if (!session.authenticated) return true;
    if (session.scopes === undefined && session.permissions === undefined) return false;
    return !sessionGrantsScope(session, scope);
  }
  if (result._tag !== "Failure") return false;
  const error = Option.getOrNull(Cause.findErrorOption(result.cause));
  if (isUndeclaredStatusError(error)) return error.status === 401 || error.status === 403;
  if (isAuthFetchError(error)) return isSessionResponse(error.cause) && !error.cause.authenticated;
  return isSessionRejectionError(error);
}

export const fetchEnvironmentSessionState = Effect.fn(
  "clientRuntime.state.fetchEnvironmentSessionState",
)(function* (input: {
  readonly prepared: PreparedConnection;
  readonly signer: Option.Option<ManagedRelay.ManagedRelayDpopSigner["Service"]>;
  readonly remoteAuthorization?: Option.Option<
    RemoteEnvironmentAuthorization.RemoteEnvironmentAuthorization["Service"]
  >;
  readonly timeoutMs?: number;
}) {
  const request = (
    timeoutMs: number,
  ): Effect.Effect<AuthSessionState, RemoteEnvironmentRequestError, HttpClient.HttpClient> =>
    executeAuthenticatedEnvironmentHttpRequest({
      ...input,
      group: "auth",
      method: "GET",
      url: (urls) => urls.session(),
      timeoutMs,
      request: ({ client, headers }) => client.session({ headers }),
      // This endpoint returns 200 with authenticated:false for expired credentials.
      isUnauthorizedResponse: (response) => !response.authenticated,
    }).pipe(
      // A timeout says nothing about grants; failing would show a busy host as read-only.
      Effect.catchTags({
        RemoteEnvironmentAuthTimeoutError: (error) => {
          const nextTimeoutMs = Math.min(timeoutMs * 2, MAX_SESSION_STATE_TIMEOUT_MS);
          return nextTimeoutMs > timeoutMs ? request(nextTimeoutMs) : Effect.fail(error);
        },
      }),
    );
  return yield* request(input.timeoutMs ?? DEFAULT_SESSION_STATE_TIMEOUT_MS);
});

function makeEnvironmentSessionAtoms<R, E>(
  runtime: Atom.AtomRuntime<EnvironmentRegistry.EnvironmentRegistry | R, E>,
) {
  const initialConfigAtom = Atom.family((environmentId: EnvironmentId) =>
    runtime.atom(
      followStreamInEnvironment(
        environmentId,
        Stream.unwrap(
          EnvironmentSupervisor.EnvironmentSupervisor.pipe(
            Effect.map((supervisor) =>
              SubscriptionRef.changes(supervisor.session).pipe(
                Stream.mapEffect(
                  Option.match({
                    onNone: () => Effect.succeed(Option.none<ServerConfig>()),
                    onSome: (session) => initialConfigOption(session.initialConfig),
                  }),
                ),
              ),
            ),
          ),
        ),
      ),
      { initialValue: Option.none() },
    ),
  );

  // This is only the bootstrap config captured when a transport session is
  // established. Consumers that need current provider/settings state must use
  // createServerEnvironmentAtoms(...).configValueAtom instead.
  const initialConfigValueAtom = Atom.family((environmentId: EnvironmentId) =>
    Atom.make((get): ServerConfig | null =>
      Option.getOrNull(
        Option.getOrElse(AsyncResult.value(get(initialConfigAtom(environmentId))), () =>
          Option.none(),
        ),
      ),
    ).pipe(Atom.withLabel(`environment-config-value:${environmentId}`)),
  );

  const preparedConnectionAtom = Atom.family((environmentId: EnvironmentId) =>
    runtime.atom(
      followStreamInEnvironment(
        environmentId,
        Stream.unwrap(
          EnvironmentSupervisor.EnvironmentSupervisor.pipe(
            Effect.map((supervisor) => SubscriptionRef.changes(supervisor.prepared)),
          ),
        ),
      ),
      { initialValue: Option.none<PreparedConnection>() },
    ),
  );

  const preparedConnectionValueAtom = Atom.family((environmentId: EnvironmentId) =>
    Atom.make((get) =>
      Option.getOrElse(AsyncResult.value(get(preparedConnectionAtom(environmentId))), () =>
        Option.none<PreparedConnection>(),
      ),
    ).pipe(Atom.withLabel(`environment-prepared-connection:${environmentId}`)),
  );

  const transportSessionAtom = Atom.family((environmentId: EnvironmentId) =>
    runtime.atom(
      followStreamInEnvironment(
        environmentId,
        Stream.unwrap(
          EnvironmentSupervisor.EnvironmentSupervisor.pipe(
            Effect.map((supervisor) => SubscriptionRef.changes(supervisor.session)),
          ),
        ),
      ),
      { initialValue: Option.none() },
    ),
  );

  const sessionStateAtom = Atom.family((environmentId: EnvironmentId) => {
    type LiveSessionAtom = Atom.Atom<AsyncResult.AsyncResult<AuthSessionState, unknown>>;
    let activeEntry: {
      readonly session: RpcSession;
      readonly targetTag: PreparedConnection["target"]["_tag"];
      readonly atom: LiveSessionAtom;
    } | null = null;

    const createLiveAtom = (
      session: RpcSession,
      targetTag: PreparedConnection["target"]["_tag"],
    ): LiveSessionAtom => {
      let consecutiveFailures = 0;
      const created: LiveSessionAtom = runtime
        .atom((get) => {
          const prepared = Option.getOrNull(get(preparedConnectionValueAtom(environmentId)));
          const connection = AsyncResult.getOrElse(get(transportSessionAtom(environmentId)), () =>
            Option.none(),
          );
          if (
            prepared === null ||
            Option.isNone(connection) ||
            activeEntry?.atom !== created
          ) {
            consecutiveFailures = 0;
            return Effect.never;
          }
          if (prepared.target._tag === "Goat2PenConnectionTarget") {
            return session.sessionState
              ? session.sessionState.pipe(Effect.catch(() => Effect.never))
              : Effect.succeed(GOAT2_PEN_SESSION_STATE);
          }
          return Effect.gen(function* () {
            const signer = yield* Effect.serviceOption(ManagedRelay.ManagedRelayDpopSigner);
            const remoteAuthorization = yield* Effect.serviceOption(
              RemoteEnvironmentAuthorization.RemoteEnvironmentAuthorization,
            );
            const client = yield* Effect.serviceOption(HttpClient.HttpClient);
            if (Option.isNone(client)) return yield* new SessionHttpClientUnavailable();
            return yield* fetchEnvironmentSessionState({
              prepared,
              signer,
              remoteAuthorization,
            }).pipe(Effect.provideService(HttpClient.HttpClient, client.value));
          }).pipe(
            Effect.tap(() =>
              Effect.sync(() => {
                consecutiveFailures = 0;
              }),
            ),
            Effect.tapError(() => {
              const delayMs = Math.min(
                SESSION_STATE_RETRY_BASE_MS * 2 ** consecutiveFailures,
                SESSION_STATE_RETRY_MAX_MS,
              );
              consecutiveFailures += 1;
              return Effect.sleep(delayMs).pipe(
                Effect.andThen(Effect.sync(() => get.refreshSelf())),
                Effect.forkScoped,
              );
            }),
          );
        })
        .pipe(
          Atom.swr({ staleTime: 30_000, revalidateOnMount: true }),
          Atom.setIdleTTL(5 * 60_000),
          Atom.withLabel(`environment-session-state-live:${environmentId}:${targetTag}`),
        );
      return created;
    };

    // Scope cached SWR grants per connected session instance and target kind: disconnect clears
    // active grants immediately, reconnect starts fresh without flashing the prior session's
    // cached grants while `phone_hello` is pending, and same-session SWR revalidations keep
    // the current grants without flicker.
    return Atom.readable(
      (get): AsyncResult.AsyncResult<AuthSessionState, unknown> => {
        const prepared = Option.getOrNull(get(preparedConnectionValueAtom(environmentId)));
        const connection = AsyncResult.getOrElse(get(transportSessionAtom(environmentId)), () =>
          Option.none(),
        );
        if (prepared === null || Option.isNone(connection)) {
          activeEntry = null;
          return AsyncResult.initial<AuthSessionState>(true);
        }
        const session = connection.value;
        const targetTag = prepared.target._tag;
        if (
          activeEntry === null ||
          activeEntry.session !== session ||
          activeEntry.targetTag !== targetTag
        ) {
          activeEntry = {
            session,
            targetTag,
            atom: createLiveAtom(session, targetTag),
          };
        }
        return get(activeEntry.atom);
      },
      (refresh) => {
        if (activeEntry !== null) {
          refresh(activeEntry.atom);
        }
      },
    ).pipe(Atom.withLabel(`environment-session-state:${environmentId}`));
  });

  /** The live RPC session for typed host-specific adapters such as GOAT 2 Memory. */
  const transportSessionValueAtom = Atom.family((environmentId: EnvironmentId) =>
    Atom.make((get) =>
      Option.getOrElse(AsyncResult.value(get(transportSessionAtom(environmentId))), () =>
        Option.none(),
      ),
    ).pipe(
      Atom.withLabel(`environment-transport-session-value:${environmentId}`),
    ),
  );

  const sessionStateValueAtom = Atom.family((environmentId: EnvironmentId) =>
    Atom.make(
      (get): AuthSessionState | null =>
        Option.getOrNull(AsyncResult.value(get(sessionStateAtom(environmentId)))) ?? null,
    ).pipe(Atom.withLabel(`environment-session-state-value:${environmentId}`)),
  );

  return {
    initialConfigAtom,
    initialConfigValueAtom,
    preparedConnectionAtom,
    preparedConnectionValueAtom,
    transportSessionValueAtom,
    sessionStateAtom,
    sessionStateValueAtom,
  };
}

const sessionAtomsByRuntime = new WeakMap<object, ReturnType<typeof makeEnvironmentSessionAtoms>>();

export function createEnvironmentSessionAtoms<R, E>(
  runtime: Atom.AtomRuntime<EnvironmentRegistry.EnvironmentRegistry | R, E>,
): ReturnType<typeof makeEnvironmentSessionAtoms<R, E>> {
  const existing = sessionAtomsByRuntime.get(runtime);
  if (existing) return existing as ReturnType<typeof makeEnvironmentSessionAtoms<R, E>>;
  const atoms = makeEnvironmentSessionAtoms(runtime);
  sessionAtomsByRuntime.set(runtime, atoms);
  return atoms;
}
